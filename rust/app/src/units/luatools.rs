//! Glue from the front door to `luatools-rs`: `zaku describe` reads a LuaTools
//! `.lua` file and prints the download plan it implies.
//!
//! Cases this glue does not cover yet fall back to the original with the exact
//! argv the process received, so the recorded cases stay byte-identical.

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use clap::ArgMatches;
use serde_json::{Map, Value, json};

use super::common::banner;
use super::fix::{show_help, unrecognized, usage_error};

const LINE_END: &str = if cfg!(windows) { "\r\n" } else { "\n" };

fn err_line(text: &str) {
    let mut out = std::io::stderr().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.write_all(LINE_END.as_bytes());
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

fn expand_user(raw: &str) -> String {
    if raw == "~" {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return home.to_string_lossy().into_owned();
        }
        return raw.to_string();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        let home = home.to_string_lossy();
        return format!("{home}/{rest}");
    }
    raw.to_string()
}

/// Approximate `str(pathlib.Path(raw))` for the paths this command prints.
fn path_display(raw: &str) -> String {
    let mut text = raw.to_string();
    while text.len() > 1
        && (text.ends_with('/') || text.ends_with('\\'))
        && !text.ends_with(":/")
        && !text.ends_with(":\\")
    {
        text.pop();
    }
    while let Some(rest) = text.strip_prefix("./").or_else(|| text.strip_prefix(".\\")) {
        if rest.is_empty() {
            break;
        }
        text = rest.to_string();
    }
    if text.is_empty() {
        ".".to_string()
    } else {
        text
    }
}

fn manifest_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix(".manifest") else {
        return false;
    };
    let Some((left, right)) = stem.rsplit_once('_') else {
        return false;
    };
    !left.is_empty()
        && !right.is_empty()
        && left.chars().all(|c| c.is_ascii_digit())
        && right.chars().all(|c| c.is_ascii_digit())
}

fn sorted_i64_keys(map: &Map<String, Value>) -> Vec<i64> {
    let mut keys: Vec<i64> = map.keys().filter_map(|k| k.parse::<i64>().ok()).collect();
    keys.sort_unstable();
    keys
}

fn plan_json(plan: &Map<String, Value>) -> Value {
    let appid = plan.get("appid").cloned().unwrap_or(json!(0));
    let depots = plan.get("depots").cloned().unwrap_or_else(|| json!({}));
    let unpinned = plan.get("unpinned").cloned().unwrap_or_else(|| json!([]));
    let keys_raw = plan.get("keys").cloned().unwrap_or_else(|| json!({}));
    let mut keys = Map::new();
    if let Some(map) = keys_raw.as_object() {
        for d in sorted_i64_keys(map) {
            let Some(value) = map.get(&d.to_string()) else {
                continue;
            };
            let attrs = value.get("attrs").and_then(Value::as_object);
            let mut entry = Map::new();
            entry.insert(
                "depot".to_string(),
                attrs
                    .and_then(|a| a.get("depot_id"))
                    .cloned()
                    .unwrap_or(json!(d)),
            );
            entry.insert(
                "encrypted".to_string(),
                attrs
                    .and_then(|a| a.get("encrypted"))
                    .cloned()
                    .unwrap_or(json!(false)),
            );
            entry.insert(
                "flag".to_string(),
                attrs
                    .and_then(|a| a.get("flag"))
                    .cloned()
                    .unwrap_or(Value::Null),
            );
            entry.insert(
                "key".to_string(),
                attrs
                    .and_then(|a| a.get("key"))
                    .cloned()
                    .unwrap_or(json!("")),
            );
            keys.insert(d.to_string(), Value::Object(entry));
        }
    }
    let hashes = plan.get("hashes").cloned().unwrap_or_else(|| json!({}));
    let tokens = plan.get("tokens").cloned().unwrap_or_else(|| json!({}));
    let names = plan.get("names").cloned().unwrap_or_else(|| json!({}));
    let sizes = plan.get("sizes").cloned().unwrap_or_else(|| json!({}));
    let disabled_depots = plan
        .get("disabled_depots")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let unknown = plan.get("unknown").cloned().unwrap_or_else(|| json!([]));
    let source = plan.get("source").cloned().unwrap_or_else(|| json!(""));

    let encrypted_depots: Vec<i64> = sorted_i64_keys(&keys)
        .into_iter()
        .filter(|d| {
            keys.get(&d.to_string())
                .and_then(|v| v.get("encrypted"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .collect();

    let mut out = Map::new();
    out.insert("appid".to_string(), appid);
    out.insert("depots".to_string(), depots);
    out.insert("unpinned".to_string(), unpinned);
    out.insert("keys".to_string(), Value::Object(keys));
    out.insert("encrypted_depots".to_string(), json!(encrypted_depots));
    out.insert("hashes".to_string(), hashes);
    out.insert("tokens".to_string(), tokens);
    out.insert("names".to_string(), names);
    out.insert("sizes".to_string(), sizes);
    out.insert("disabled_depots".to_string(), disabled_depots);
    out.insert("unknown".to_string(), unknown);
    out.insert("source".to_string(), source);
    Value::Object(out)
}

use crate::units::appinfo::{AppInfoView, credentials, human, load_appinfo};
use crate::units::common::{home_dir, join_path, norm_path, py_int, py_json, py_repr};
use std::path::PathBuf;
use steamcmd_rs::port::Credentials;

const DEFAULT_BRANCH: &str = "public";
const MIN_FREE_BYTES: i64 = 2 << 30;
const MANIFEST_SOURCES: [&str; 4] = ["mirror", "archive", "cdn", "auto"];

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

fn attrs_of<'a>(value: &'a Value, class: &str) -> Option<&'a Map<String, Value>> {
    let object = value.as_object()?;
    if object.get("$object").and_then(Value::as_str) == Some(class) {
        object.get("attrs").and_then(Value::as_object)
    } else {
        None
    }
}

fn plan_attrs(plan: &Value) -> Option<&Map<String, Value>> {
    plan.get("attrs").and_then(Value::as_object)
}

fn value_key(attrs: &Map<String, Value>, key: &str) -> String {
    attrs
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

#[derive(Clone)]
struct Resolved {
    depot: i64,
    manifest: i64,
    why: String,
    superseded: bool,
}

impl Resolved {
    fn fetchable(&self) -> bool {
        self.manifest > 0
    }
    fn to_json(&self) -> Value {
        json!({
            "depot": self.depot,
            "manifest": self.manifest,
            "why": self.why,
            "superseded": self.superseded,
        })
    }
}

struct Pkg {
    root: String,
    lua: Option<PathBuf>,
    manifests: std::collections::BTreeMap<i64, PathBuf>,
    stray: Vec<String>,
    notes: Vec<String>,
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn mkdtemp(prefix: &str) -> Result<TempDir, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "{prefix}{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).map_err(|err| format!("{err}"))?;
    Ok(TempDir(dir))
}

fn manifest_info(path: &Path) -> Option<Value> {
    manifest_rs::port::read(Value::String(path.to_string_lossy().into_owned()))
        .ok()
        .flatten()
}

fn manifest_field(info: &Value, key: &str) -> i64 {
    as_i64(info.get(key).unwrap_or(&Value::Null))
}

fn manifest_encrypted(info: &Value) -> bool {
    info.get("filenames_encrypted")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn depot_marker(depot_id: i64, manifest_id: i64, branch: &str, index: i64, name: &str) -> Value {
    json!({
        "$object": "Depot",
        "attrs": {
            "depot_id": depot_id,
            "manifest_id": manifest_id,
            "branch": branch,
            "index": index,
            "name": name,
            "maxsize": 0,
            "oslist": "",
            "osarch": "",
            "language": "",
            "encrypted": false,
            "language_source": "",
            "content_below_threshold": false,
        }
    })
}

fn read_package_dir(root: &Path, appid: i64) -> Result<Pkg, String> {
    let mut pkg = Pkg {
        root: norm_path(&root.to_string_lossy()),
        lua: None,
        manifests: std::collections::BTreeMap::new(),
        stray: Vec::new(),
        notes: Vec::new(),
    };
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(read) = std::fs::read_dir(root) {
        for entry in read.flatten() {
            entries.push((
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            ));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path) in &entries {
        if !name.to_lowercase().ends_with(".lua") {
            continue;
        }
        let parsed =
            luatools_rs::port::read_lua(Value::String(path.to_string_lossy().into_owned()), appid);
        let Ok(plan) = parsed else {
            continue;
        };
        let plan_app = plan_attrs(&plan)
            .map(|attrs| as_i64(attrs.get("appid").unwrap_or(&Value::Null)))
            .unwrap_or(0);
        if plan_app != 0 {
            pkg.lua = Some(path.clone());
            break;
        }
        pkg.stray.push(name.clone());
    }
    for (name, path) in &entries {
        if !name.to_lowercase().ends_with(".manifest") {
            continue;
        }
        let parsed = luatools_rs::port::from_manifest_name(name.clone());
        let pair = match parsed {
            Ok(value) => value,
            Err(_) => {
                pkg.stray.push(name.clone());
                continue;
            }
        };
        let parts = pair
            .get("$tuple")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let depot = parts.first().map(as_i64).unwrap_or(0);
        let path_buf = path.clone();
        pkg.manifests.insert(depot, path_buf);
    }
    if pkg.lua.is_none() && pkg.manifests.is_empty() {
        return Err(format!(
            "nothing usable in {}: no .lua that names an app and no file named <depot>_<manifest>.manifest",
            norm_path(&root.to_string_lossy())
        ));
    }
    Ok(pkg)
}

fn stage_package(spec: &str, appid: i64) -> Result<Pkg, String> {
    let src = PathBuf::from(expand_user(spec));
    if !src.exists() {
        return Err(format!(
            "no such file or directory: {}",
            norm_path(&src.to_string_lossy())
        ));
    }
    if src.is_dir() {
        return read_package_dir(&src, appid);
    }
    let lower = src
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if lower.ends_with(".lua") {
        let parent = src
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let mut pkg = read_package_dir(&parent, appid)?;
        pkg.lua = Some(src);
        return Ok(pkg);
    }
    if lower.ends_with(".manifest") || manifest_name(&lower) {
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let parsed = luatools_rs::port::from_manifest_name(name)
            .map_err(|e| e.strip_prefix("ValueError: ").unwrap_or(&e).to_string())?;
        let parts = parsed
            .get("$tuple")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let depot_id = parts.first().map(as_i64).unwrap_or(0);
        let parent = src
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let mut pkg = read_package_dir(&parent, appid)?;
        pkg.manifests.insert(depot_id, src);
        return Ok(pkg);
    }
    Err(format!(
        "{} is not a .zip, a .lua, a .manifest or a directory. A LuaTools package is the <appid>.zip it serves; anything else should be unpacked first, and a folder of them works too.",
        norm_path(&src.to_string_lossy())
    ))
}

fn extract_zip(src: &Path, staging: &Path) -> Result<(), String> {
    let file = std::fs::File::open(src).map_err(|err| format!("{err}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|err| format!("{err}"))?;
    let mut names: Vec<String> = Vec::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|err| format!("{err}"))?;
        if entry.is_dir() {
            continue;
        }
        names.push(entry.name().map_err(|err| format!("{err}"))?.to_string());
    }
    for orig in &names {
        let name = orig.replace('\\', "/");
        let bad = name.starts_with('/') || name.starts_with("../") || name.contains("/../");
        let parts: Vec<&str> = name
            .split('/')
            .filter(|p| !p.is_empty() && *p != ".")
            .collect();
        if bad || parts.contains(&"..") {
            return Err(format!(
                "refusing {orig}: it writes outside the destination"
            ));
        }
    }
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|err| format!("{err}"))?;
        let raw = entry
            .name()
            .map_err(|err| format!("{err}"))?
            .replace('\\', "/");
        if raw.ends_with('/') {
            continue;
        }
        let target = staging.join(&raw);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|err| format!("{err}"))?;
        }
        let mut out = std::fs::File::create(&target).map_err(|err| format!("{err}"))?;
        std::io::copy(&mut entry, &mut out).map_err(|err| format!("{err}"))?;
    }
    Ok(())
}

fn holds_game_files(dest: &Path) -> bool {
    if !dest.is_dir() {
        return false;
    }
    let skip = [".DepotDownloader", "Zakuinfo.txt", ".zaku"];
    let mut stack = vec![dest.to_path_buf()];
    while let Some(here) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&here) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if skip.contains(&name.as_str()) {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                return true;
            }
        }
    }
    false
}

fn manifest_sidecar(
    depot_id: i64,
    manifest_id: i64,
    lua: &Path,
    out_dir: &str,
    source: &str,
    app_id: i64,
    quiet: bool,
) -> Result<Option<PathBuf>, String> {
    if depot_id <= 0 || manifest_id <= 0 {
        return Err(format!(
            "depot {depot_id} manifest {manifest_id} is not a pair of ids this can fetch; the lua should pin a depot and a manifest"
        ));
    }
    let name = cdn_rs::port::manifest_name(depot_id, manifest_id)?;
    let parent = lua
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let beside = parent.join(&name);
    if beside.is_file() {
        return Ok(Some(beside));
    }
    note(
        quiet,
        &format!(
            "no {name} beside the lua; fetching the manifest listing for depot {depot_id} manifest {manifest_id} rather than asking Steam for it, which needs an entitlement this session may not have"
        ),
    );
    let cache = cdn_rs::port::cache_dir(Value::String(out_dir.to_string()))?;
    let target = cache.join(&name);
    let fetched = fetch_rs::port::fetch_manifest(
        depot_id,
        manifest_id,
        out_dir.to_string(),
        source.to_string(),
        app_id,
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
        return Ok(None);
    };
    if raw.is_empty() {
        warn(&format!(
            "could not fetch the manifest listing for depot {depot_id} manifest {manifest_id} ({}); the download will have to ask Steam for it, which fails with HTTP 401 on a build this session does not own",
            if where_from.is_empty() {
                "no source answered"
            } else {
                &where_from
            }
        ));
        return Ok(None);
    }
    let header = manifest_rs::port::read_from_bytes(raw.clone(), String::new())?;
    let matches = header.as_ref().is_some_and(|info| {
        manifest_field(info, "depot_id") == depot_id
            && manifest_field(info, "manifest_id") == manifest_id
    });
    if !matches {
        let got = match &header {
            Some(info) => format!(
                "depot {} manifest {}",
                manifest_field(info, "depot_id"),
                manifest_field(info, "manifest_id")
            ),
            None => "an unreadable manifest".to_string(),
        };
        return Err(format!(
            "{where_from} answered with {got}, not depot {depot_id} manifest {manifest_id}. Refusing to download a build that was not asked for."
        ));
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("{err}"))?;
    }
    std::fs::write(&target, &raw).map_err(|err| format!("{err}"))?;
    note(
        quiet,
        &format!(
            "manifest listing: {} bytes from {where_from}",
            comma_u64(raw.len() as u64)
        ),
    );
    Ok(Some(target))
}

fn free_space_check(dest: &str, needed: i64, quiet: bool) -> Result<(), String> {
    if needed <= 0 {
        return Ok(());
    }
    let Some(free) = steamcmd_rs::port::free_bytes(Path::new(dest)) else {
        warn("could not read free space; going ahead anyway");
        return Ok(());
    };
    if free < needed.max(MIN_FREE_BYTES) {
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

fn dict_pairs(value: &Value) -> Vec<(Value, Value)> {
    let Some(items) = value.get("$dict").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let pair = item.as_array()?;
            Some((pair.first()?.clone(), pair.get(1)?.clone()))
        })
        .collect()
}

/// Every depot the lua plan mentions, sorted, without the app id itself.
fn plan_depot_ids(attrs: &Map<String, Value>) -> Vec<i64> {
    let appid = as_i64(attrs.get("appid").unwrap_or(&Value::Null));
    let mut seen: std::collections::BTreeSet<i64> = std::collections::BTreeSet::new();
    for key in [
        "depots",
        "keys",
        "hashes",
        "disabled_depots",
        "disabled_keys",
        "names",
        "sizes",
    ] {
        if let Some(map) = attrs.get(key).and_then(Value::as_object) {
            for depot in map.keys().filter_map(|k| k.parse::<i64>().ok()) {
                seen.insert(depot);
            }
        }
    }
    if appid != 0 {
        seen.remove(&appid);
    }
    seen.into_iter().collect()
}

/// `resolve_manifests`: pinned beats public, public beats a commented pin.
fn resolve_manifests(
    attrs: &Map<String, Value>,
    public: &std::collections::BTreeMap<i64, i64>,
) -> Vec<Resolved> {
    let map_i64 = |key: &str| -> std::collections::BTreeMap<i64, i64> {
        let mut out = std::collections::BTreeMap::new();
        if let Some(map) = attrs.get(key).and_then(Value::as_object) {
            for (k, v) in map {
                if let Ok(depot) = k.parse::<i64>() {
                    out.insert(depot, as_i64(v));
                }
            }
        }
        out
    };
    let depots = map_i64("depots");
    let disabled = map_i64("disabled_depots");
    let mut out = Vec::new();
    for depot in plan_depot_ids(attrs) {
        let pin = depots.get(&depot).copied().unwrap_or(0);
        let commented = disabled.get(&depot).copied().unwrap_or(0);
        let current = public.get(&depot).copied().unwrap_or(0);
        if pin > 0 {
            out.push(Resolved {
                depot,
                manifest: pin,
                why: "pinned in the lua".to_string(),
                superseded: current > 0 && current != pin,
            });
        } else if current > 0 {
            out.push(Resolved {
                depot,
                manifest: current,
                why: "current on public".to_string(),
                superseded: false,
            });
        } else if commented > 0 {
            out.push(Resolved {
                depot,
                manifest: commented,
                why: "only in a commented line".to_string(),
                superseded: false,
            });
        } else {
            out.push(Resolved {
                depot,
                manifest: 0,
                why: "no manifest anywhere".to_string(),
                superseded: false,
            });
        }
    }
    out
}

struct LuaArgs {
    package: Option<String>,
    quiet: bool,
    want_json: bool,
    help: bool,
    steam_user: String,
    steam_pass: Option<String>,
    steamcmd_exe: String,
    depotdownloader_exe: String,
    steam_home: String,
    cellid: String,
    lancache: bool,
    max_downloads: i64,
    max_threads: i64,
    manifest_source: String,
    os: String,
    all_platforms: bool,
    app: String,
    out: String,
    branch: String,
    public: bool,
    login: bool,
    config_vdf: String,
    no_config_vdf: bool,
    keep_going: bool,
    validate: bool,
    dry_run: bool,
}

fn parse_luatools_args(matches: &ArgMatches) -> Result<Result<LuaArgs, ExitCode>, ExitCode> {
    let mut a = LuaArgs {
        package: None,
        quiet: false,
        want_json: false,
        help: matches.get_count("help") > 0,
        steam_user: String::new(),
        steam_pass: None,
        steamcmd_exe: String::new(),
        depotdownloader_exe: String::new(),
        steam_home: String::new(),
        cellid: String::new(),
        lancache: false,
        max_downloads: 0,
        max_threads: 0,
        manifest_source: "auto".to_string(),
        os: String::new(),
        all_platforms: false,
        app: String::new(),
        out: String::new(),
        branch: String::new(),
        public: false,
        login: false,
        config_vdf: String::new(),
        no_config_vdf: false,
        keep_going: false,
        validate: false,
        dry_run: false,
    };
    let bool_flags = [
        "--json",
        "--quiet",
        "--lancache",
        "--all-platforms",
        "--public",
        "--login",
        "--no-config-vdf",
        "--keep-going",
        "--validate",
        "--dry-run",
    ];
    let value_flags = [
        "--steam-user",
        "--steam-pass",
        "--steamcmd",
        "--depotdownloader",
        "--steam-home",
        "--max-running",
        "--cellid",
        "--max-downloads",
        "--manifest-source",
        "--os",
        "--app",
        "--out",
        "--branch",
        "--config-vdf",
        "--max-threads",
    ];
    let mut unknown: Vec<String> = Vec::new();
    let mut iter = matches
        .get_many::<OsString>("args")
        .into_iter()
        .flatten()
        .peekable();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        if text == "-h" || text == "--help" {
            a.help = true;
            continue;
        }
        if text.starts_with('-') && text != "-" {
            let (name, inline) = match text.split_once('=') {
                Some((n, v)) => (n.to_string(), Some(v.to_string())),
                None => (text.clone(), None),
            };
            if bool_flags.contains(&name.as_str()) {
                match name.as_str() {
                    "--json" => a.want_json = true,
                    "--quiet" => a.quiet = true,
                    "--lancache" => a.lancache = true,
                    "--all-platforms" => a.all_platforms = true,
                    "--public" => a.public = true,
                    "--login" => a.login = true,
                    "--no-config-vdf" => a.no_config_vdf = true,
                    "--keep-going" => a.keep_going = true,
                    "--validate" => a.validate = true,
                    "--dry-run" => a.dry_run = true,
                    _ => {}
                }
                continue;
            }
            if !value_flags.contains(&name.as_str()) {
                unknown.push(text);
                continue;
            }
            let value = match inline {
                Some(v) => v,
                None => match iter.next() {
                    Some(v) => v.to_string_lossy().to_string(),
                    None => {
                        return Err(usage_error(
                            "luatools",
                            "zaku luatools",
                            &format!("argument {name}: expected one argument"),
                        ));
                    }
                },
            };
            match name.as_str() {
                "--steam-user" => a.steam_user = value,
                "--steam-pass" => a.steam_pass = Some(value),
                "--steamcmd" => a.steamcmd_exe = value,
                "--depotdownloader" => a.depotdownloader_exe = value,
                "--steam-home" => a.steam_home = value,
                "--cellid" => a.cellid = value,
                "--max-running" => {
                    if py_int(&value).is_none() {
                        return Err(usage_error(
                            "luatools",
                            "zaku luatools",
                            &format!("argument --max-running: invalid int value: '{value}'"),
                        ));
                    }
                }
                "--max-downloads" => {
                    let Some(n) = py_int(&value) else {
                        return Err(usage_error(
                            "luatools",
                            "zaku luatools",
                            &format!("argument --max-downloads: invalid int value: '{value}'"),
                        ));
                    };
                    a.max_downloads = n;
                }
                "--max-threads" => {
                    let Some(n) = py_int(&value) else {
                        return Err(usage_error(
                            "luatools",
                            "zaku luatools",
                            &format!("argument --max-threads: invalid int value: '{value}'"),
                        ));
                    };
                    a.max_threads = n;
                }
                "--manifest-source" => {
                    if !MANIFEST_SOURCES.contains(&value.as_str()) {
                        return Err(usage_error(
                            "luatools",
                            "zaku luatools",
                            &format!(
                                "argument --manifest-source: invalid choice: '{value}' (choose from 'mirror', 'archive', 'cdn', 'auto')"
                            ),
                        ));
                    }
                    a.manifest_source = value;
                }
                "--os" => a.os = value,
                "--app" => a.app = value,
                "--out" => a.out = value,
                "--branch" => a.branch = value,
                "--config-vdf" => a.config_vdf = value,
                _ => {}
            }
            continue;
        }
        if a.package.is_none() {
            a.package = Some(text);
        } else {
            unknown.push(text);
        }
    }
    if a.help {
        return Ok(Err(show_help("luatools")));
    }
    if !unknown.is_empty() {
        return Err(unrecognized(&unknown.join(" ")));
    }
    if a.package.is_none() {
        return Err(usage_error(
            "luatools",
            "zaku luatools",
            "the following arguments are required: package",
        ));
    }
    Ok(Ok(a))
}

fn run_luatools(matches: &ArgMatches) -> ExitCode {
    let mut a = match parse_luatools_args(matches) {
        Ok(Ok(a)) => a,
        Ok(Err(code)) => return code,
        Err(code) => return code,
    };
    let spec = a.package.take().unwrap_or_default();
    let quiet = a.quiet;
    let want_json = a.want_json;
    banner(quiet);

    let raw_cell = a.cellid.trim().to_string();
    if !raw_cell.is_empty() && !raw_cell.chars().all(|c| c.is_ascii_digit()) {
        error(&format!(
            "--cellid must be a CDN cell number, not {}. Leave it out to use the cell Steam suggests, which is what a run reported in its log as 'Using Steam3 suggested CellID: N'.",
            py_repr(&raw_cell)
        ));
        return ExitCode::from(1);
    }

    let home = match home_dir() {
        Some(home) => home,
        None => {
            error("cannot determine the home directory");
            return ExitCode::from(1);
        }
    };
    let root = if a.out.trim().is_empty() {
        join_path(&home, "zakuro-depots")
    } else {
        norm_path(&expand_user(a.out.trim()))
    };

    let asked_appid = {
        let raw = a.app.trim();
        if !raw.is_empty() && raw.chars().all(|c| c.is_ascii_digit()) {
            raw.parse::<i64>().unwrap_or(0)
        } else {
            0
        }
    };

    rule(quiet, "reading the package");
    let expanded = expand_user(&spec);
    let src_path = PathBuf::from(&expanded);
    let _staging_guard: Option<TempDir>;
    let mut pkg: Pkg;
    let is_zip = src_path.is_file()
        && std::fs::File::open(&src_path)
            .ok()
            .and_then(|file| zip::ZipArchive::new(file).ok())
            .is_some();
    if is_zip {
        let guard = match mkdtemp("zakuro-luatools-") {
            Ok(guard) => guard,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        if let Err(message) = extract_zip(&src_path, &guard.0) {
            error(&message);
            return ExitCode::from(1);
        }
        pkg = match read_package_dir(&guard.0, asked_appid) {
            Ok(pkg) => pkg,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        let src_name = src_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        pkg.notes.push(format!("unpacked {src_name}"));
        _staging_guard = Some(guard);
    } else {
        _staging_guard = None;
        pkg = match stage_package(&spec, asked_appid) {
            Ok(pkg) => pkg,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
    }

    if !pkg.stray.is_empty() {
        note(
            quiet,
            &format!(
                "ignored {} file(s) that are neither a usable lua nor a named manifest: {}",
                pkg.stray.len(),
                pkg.stray
                    .iter()
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    for line in &pkg.notes {
        note(quiet, line);
    }

    let mut plan: Option<Value> = None;
    if let Some(lua) = &pkg.lua {
        let parsed = match luatools_rs::port::read_lua(
            Value::String(lua.to_string_lossy().into_owned()),
            asked_appid,
        ) {
            Ok(value) => value,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        let attrs = plan_attrs(&parsed).cloned().unwrap_or_default();
        let plan_app = as_i64(attrs.get("appid").unwrap_or(&Value::Null));
        let pinned = attrs
            .get("depots")
            .and_then(Value::as_object)
            .map(Map::len)
            .unwrap_or(0);
        let commented = attrs
            .get("disabled_depots")
            .and_then(Value::as_object)
            .map(Map::len)
            .unwrap_or(0);
        let lua_name = lua
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        note(
            quiet,
            &format!(
                "{lua_name}: app {}, {pinned} pinned depot(s), {commented} commented out",
                if plan_app == 0 {
                    "(none)".to_string()
                } else {
                    plan_app.to_string()
                }
            ),
        );
        let unknown: Vec<String> = attrs
            .get("unknown")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if !unknown.is_empty() {
            let mut names = unknown;
            names.sort();
            names.dedup();
            warn(&format!(
                "unrecognised directive(s) in the lua, which may change the plan: {}",
                names.join(", ")
            ));
        }
        plan = Some(parsed);
    } else {
        warn("no lua in the package; the manifests will have to speak for themselves");
    }

    let plan_map = plan
        .as_ref()
        .map(|p| plan_attrs(p).cloned().unwrap_or_default());
    let pinned: Option<std::collections::BTreeSet<i64>> = plan_map.as_ref().map(|attrs| {
        attrs
            .get("depots")
            .and_then(Value::as_object)
            .map(|map| map.keys().filter_map(|k| k.parse::<i64>().ok()).collect())
            .unwrap_or_default()
    });

    let mut files: std::collections::BTreeMap<i64, PathBuf> = std::collections::BTreeMap::new();
    let mut from_sidecar: Vec<Resolved> = Vec::new();
    for (depot_id, path) in &pkg.manifests {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(info) = manifest_info(path) else {
            warn(&format!(
                "depot {depot_id}: {name} could not be read, so it is not used as a file list; the manifest id will be asked for by number"
            ));
            continue;
        };
        let info_depot = manifest_field(&info, "depot_id");
        let info_manifest = manifest_field(&info, "manifest_id");
        if info_depot != *depot_id || info_manifest <= 0 {
            warn(&format!(
                "depot {depot_id}: {name} says it is depot {info_depot} manifest {info_manifest}, so it does not match its name and is not used"
            ));
            continue;
        }
        if let Some(pins) = &pinned
            && !pins.contains(depot_id)
        {
            warn(&format!(
                "depot {depot_id}: {name} is not a depot this lua pins, so it belongs to another package and is not used here. A lua and its sidecars want their own directory -- one package per folder."
            ));
            continue;
        }
        files.insert(*depot_id, path.clone());
        from_sidecar.push(Resolved {
            depot: *depot_id,
            manifest: info_manifest,
            why: "from the .manifest file".to_string(),
            superseded: false,
        });
    }

    let appid = if asked_appid != 0 {
        asked_appid
    } else {
        plan_map
            .as_ref()
            .map(|attrs| as_i64(attrs.get("appid").unwrap_or(&Value::Null)))
            .unwrap_or(0)
    };
    if appid == 0 {
        error(
            "the package names no app id, and a .manifest file does not carry one -- pass --app so the tool knows which app these depots belong to",
        );
        return ExitCode::from(1);
    }

    let branch = if a.branch.is_empty() {
        DEFAULT_BRANCH.to_string()
    } else {
        a.branch.clone()
    };
    let creds_login = credentials(&a.steam_user, a.steam_pass.as_deref());

    let mut public: std::collections::BTreeMap<i64, i64> = std::collections::BTreeMap::new();
    let mut info: Option<AppInfoView> = None;
    if a.public && plan.is_some() {
        rule(quiet, "app info");
        match load_appinfo(appid, &a.steamcmd_exe, &a.steam_home, &creds_login, quiet) {
            Ok(value) => {
                let view = AppInfoView::from_value(&value);
                if let Some(view) = view {
                    for depot in &view.depots {
                        if depot.branch == branch && depot.manifest_id > 0 {
                            public.insert(depot.depot_id, depot.manifest_id);
                        }
                    }
                    info = Some(view);
                }
            }
            Err(message) => {
                warn(&format!(
                    "could not read app {appid} info ({message}); falling back to what the package says"
                ));
            }
        }
    }

    rule(quiet, "resolving");
    let mut resolved: Vec<Resolved>;
    if let Some(attrs) = &plan_map {
        resolved = resolve_manifests(attrs, &public);
        let mut by_depot: std::collections::BTreeMap<i64, Resolved> =
            resolved.into_iter().map(|r| (r.depot, r)).collect();
        for entry in &from_sidecar {
            by_depot.insert(entry.depot, entry.clone());
        }
        resolved = by_depot.into_values().collect();
    } else {
        resolved = from_sidecar.clone();
    }

    let mut target_os = a.os.trim().to_string();
    if a.all_platforms {
        if !target_os.is_empty() {
            note(
                quiet,
                "--all-platforms overrides --os; keeping every platform",
            );
        }
        target_os.clear();
    }
    let names_map = |depot: i64| -> String {
        plan_map
            .as_ref()
            .and_then(|attrs| attrs.get("names"))
            .and_then(Value::as_object)
            .and_then(|map| map.get(&depot.to_string()))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    if !target_os.is_empty() && plan.is_some() {
        let mut kept: Vec<Resolved> = Vec::new();
        for entry in &resolved {
            let name = names_map(entry.depot);
            let verdict = plan_rs::port::os_matches(String::new(), name.clone(), target_os.clone())
                .unwrap_or_else(|_| json!({"$tuple": [true, ""]}));
            let parts = verdict
                .get("$tuple")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let ok = parts.first().and_then(Value::as_bool).unwrap_or(true);
            let why = parts
                .get(1)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if !ok {
                let shown = if name.is_empty() {
                    "no name".to_string()
                } else {
                    name
                };
                note(
                    quiet,
                    &format!("depot {} ({shown}) skipped: {why}", entry.depot),
                );
                continue;
            }
            kept.push(entry.clone());
        }
        if kept.is_empty() {
            let listed: Vec<String> = resolved
                .iter()
                .take(8)
                .map(|r| {
                    let name = names_map(r.depot);
                    format!("{}={}", r.depot, if name.is_empty() { "?" } else { &name })
                })
                .collect();
            error(&format!(
                "no depot in this package is for {target_os}. Its depots are named: {}. Pass --all-platforms if you want them anyway.",
                listed.join(", ")
            ));
            return ExitCode::from(1);
        }
        note(
            quiet,
            &format!(
                "{} of {} depot(s) kept for {target_os}",
                kept.len(),
                resolved.len()
            ),
        );
        resolved = kept;
    }

    let wanted: Vec<i64> = resolved
        .iter()
        .filter(|r| r.fetchable())
        .map(|r| r.depot)
        .collect();
    for entry in resolved.iter().filter(|r| !r.fetchable()) {
        warn(&format!(
            "depot {} has no manifest anywhere -- not pinned, not on public, not even in a commented line -- so there is nothing to ask for and it is skipped",
            entry.depot
        ));
    }
    if wanted.is_empty() {
        error(
            "no depot in this package has a manifest to fetch. `zaku describe` on the lua will say what it does contain.",
        );
        return ExitCode::from(1);
    }
    let plan_appid = plan_map
        .as_ref()
        .map(|attrs| as_i64(attrs.get("appid").unwrap_or(&Value::Null)))
        .unwrap_or(0);

    for entry in &resolved {
        if !entry.fetchable() {
            continue;
        }
        let mark = if entry.superseded {
            "  ** older than what public ships"
        } else {
            ""
        };
        let name = names_map(entry.depot);
        note(
            quiet,
            &format!(
                "  depot {} manifest {} ({}){}{mark}",
                entry.depot,
                entry.manifest,
                entry.why,
                if name.is_empty() {
                    String::new()
                } else {
                    format!("  [{name}]")
                }
            ),
        );
        if !files.contains_key(&entry.depot)
            && let Some(lua_path) = pkg.lua.clone()
        {
            let source = if a.manifest_source.is_empty() {
                "auto"
            } else {
                &a.manifest_source
            };
            let fetched = manifest_sidecar(
                entry.depot,
                entry.manifest,
                &lua_path,
                &root,
                source,
                if plan_appid != 0 {
                    plan_appid
                } else {
                    asked_appid
                },
                quiet,
            );
            match fetched {
                Ok(Some(path)) => {
                    files.insert(entry.depot, path);
                }
                Ok(None) => {}
                Err(message) => {
                    error(&message);
                    return ExitCode::from(1);
                }
            }
        }
        if let Some(path) = files.get(&entry.depot)
            && let Some(header) = manifest_info(path)
        {
            let size = manifest_field(&header, "size_on_disk");
            if size > 0 {
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                note(
                    quiet,
                    &format!(
                        "    {file_name}: {} on disk{}",
                        human(size),
                        if manifest_encrypted(&header) {
                            "  (filenames encrypted)"
                        } else {
                            ""
                        }
                    ),
                );
            }
        }
    }

    rule(quiet, "depot keys");
    let mut lua_keys_map: std::collections::BTreeMap<i64, String> =
        std::collections::BTreeMap::new();
    if let Some(attrs) = &plan_map {
        let mut all_keys: std::collections::BTreeMap<i64, Value> =
            std::collections::BTreeMap::new();
        if let Some(map) = attrs.get("disabled_keys").and_then(Value::as_object) {
            for (k, v) in map {
                if let Ok(depot) = k.parse::<i64>() {
                    all_keys.insert(depot, v.clone());
                }
            }
        }
        if let Some(map) = attrs.get("keys").and_then(Value::as_object) {
            for (k, v) in map {
                if let Ok(depot) = k.parse::<i64>() {
                    all_keys.insert(depot, v.clone());
                }
            }
        }
        for (depot, marker) in all_keys {
            if let Some(key_attrs) = attrs_of(&marker, "DepotKey") {
                let encrypted = key_attrs
                    .get("encrypted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let key = value_key(key_attrs, "key");
                if encrypted && !key.is_empty() {
                    lua_keys_map.insert(depot, key);
                }
            }
        }
    }
    let lua_keys_json: Value = {
        let pairs: Vec<Value> = lua_keys_map
            .iter()
            .map(|(depot, key)| json!([depot, key]))
            .collect();
        json!({"$dict": pairs})
    };
    let wanted_json: Value = Value::Array(wanted.iter().map(|d| Value::from(*d)).collect());
    let vdf_hint = a.config_vdf.trim().to_string();
    let found_vdf = depotkeys_rs::port::find_config_vdf(&vdf_hint);
    let found_json = match &found_vdf {
        Some(path) => {
            let display = path.to_string_lossy().into_owned();
            let outcome = match std::fs::read(path) {
                Err(err) => json!({"read_error": err.to_string()}),
                Ok(raw) => {
                    let head = &raw[..raw.len().min(4096)];
                    if head.contains(&0) {
                        match vdf_rs::port::loads_binary(raw) {
                            Ok(tree) => json!({"encoding": "binary", "tree": tree}),
                            Err(err) => {
                                json!({"parse_error": err.strip_prefix("VdfError: ").unwrap_or(&err)})
                            }
                        }
                    } else {
                        let text = String::from_utf8_lossy(&raw).into_owned();
                        match vdf_rs::port::loads(text) {
                            Ok(tree) => json!({"encoding": "text", "tree": tree}),
                            Err(err) => {
                                json!({"parse_error": err.strip_prefix("VdfError: ").unwrap_or(&err)})
                            }
                        }
                    }
                }
            };
            json!({"present": true, "display": display, "outcome": outcome})
        }
        None => json!({"present": false}),
    };
    let resolution = match depotkeys_rs::port::resolve(
        Some(lua_keys_json),
        Some(wanted_json),
        vdf_hint.clone(),
        !a.no_config_vdf,
        found_json,
    ) {
        Ok(value) => value,
        Err(message) => {
            error(&message);
            return ExitCode::from(1);
        }
    };
    if let Some(log_note) = resolution.get("$log_note").and_then(Value::as_str) {
        note(quiet, log_note);
    }
    let mut keys_map: std::collections::BTreeMap<i64, String> = std::collections::BTreeMap::new();
    for (key, value) in dict_pairs(resolution.get("keys").unwrap_or(&Value::Null)) {
        if let Some(text) = value.as_str() {
            keys_map.insert(as_i64(&key), text.to_string());
        }
    }
    let mut origins_map: std::collections::BTreeMap<i64, String> =
        std::collections::BTreeMap::new();
    for (key, value) in dict_pairs(resolution.get("origins").unwrap_or(&Value::Null)) {
        if let Some(text) = value.as_str() {
            origins_map.insert(as_i64(&key), text.to_string());
        }
    }
    let config_vdf_field = resolution
        .get("config_vdf")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let config_vdf_error = resolution
        .get("config_vdf_error")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let missing: Vec<i64> = resolution
        .get("missing")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(as_i64).collect())
        .unwrap_or_default();

    let mut origin_counts: std::collections::BTreeMap<String, i64> =
        std::collections::BTreeMap::new();
    for origin in origins_map.values() {
        *origin_counts.entry(origin.clone()).or_insert(0) += 1;
    }
    if !origin_counts.is_empty() {
        let parts: Vec<String> = origin_counts
            .iter()
            .map(|(where_, count)| format!("{count} from {where_}"))
            .collect();
        note(quiet, &format!("depot keys: {}", parts.join(", ")));
    }
    if !config_vdf_field.is_empty() {
        note(quiet, &format!("read {config_vdf_field}"));
    } else if !config_vdf_error.is_empty() {
        warn(&config_vdf_error);
    }
    if !missing.is_empty() {
        let listed: Vec<String> = missing.iter().take(10).map(|d| d.to_string()).collect();
        warn(&format!(
            "{} depot(s) have no key from the lua or config.vdf: {} -- each must be unencrypted to fetch, and the download will say so if not",
            missing.len(),
            listed.join(", ")
        ));
    }

    let (installdir, info_name, info_buildid) = match &info {
        Some(view) => (view.installdir.clone(), view.name.clone(), view.buildid),
        None => (String::new(), format!("app {appid}"), 0),
    };
    let folder = match appinfo_rs::port::destination(
        Value::String(root.clone()),
        appid,
        installdir,
        info_name.clone(),
    ) {
        Ok(Value::String(folder)) => folder,
        _ => format!("app_{appid}"),
    };
    let dest = join_path(&root, &folder);
    let depots: Vec<Value> = resolved
        .iter()
        .filter(|r| r.fetchable())
        .map(|r| depot_marker(r.depot, r.manifest, &branch, 0, &names_map(r.depot)))
        .collect();

    let sizes_map: &Map<String, Value> = plan_map
        .as_ref()
        .and_then(|attrs| attrs.get("sizes"))
        .and_then(Value::as_object)
        .map(|m| m as &Map<String, Value>)
        .unwrap_or_else(|| {
            static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
            EMPTY.get_or_init(Map::new)
        });
    let mut total: i64 = 0;
    let mut unsized_list: Vec<String> = Vec::new();
    for entry in &resolved {
        if !entry.fetchable() {
            continue;
        }
        let known = sizes_map
            .get(&entry.depot.to_string())
            .map(as_i64)
            .unwrap_or(0);
        if known > 0 {
            total += known;
            continue;
        }
        let header = files.get(&entry.depot).and_then(|p| manifest_info(p));
        let size = header
            .as_ref()
            .map(|h| manifest_field(h, "size_on_disk"))
            .unwrap_or(0);
        if size > 0 {
            total += size;
        } else {
            unsized_list.push(entry.depot.to_string());
        }
    }
    if !unsized_list.is_empty() {
        warn(&format!(
            "{} depot(s) have no readable manifest file, so their size is not in this estimate: {}. What is quoted is therefore a floor, and the free-space check can only be as good as it is.",
            unsized_list.len(),
            unsized_list
                .iter()
                .take(10)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    if want_json {
        let depots_json: Vec<Value> = resolved.iter().map(|r| r.to_json()).collect();
        let mut manifest_files_json = Map::new();
        for (depot, path) in &files {
            manifest_files_json.insert(
                depot.to_string(),
                Value::String(norm_path(&path.to_string_lossy())),
            );
        }
        let mut origins_json = Map::new();
        for (depot, origin) in &origins_map {
            origins_json.insert(depot.to_string(), Value::String(origin.clone()));
        }
        let mut missing_sorted = missing.clone();
        missing_sorted.sort_unstable();
        let keys_json = json!({
            "depots": keys_map.keys().cloned().collect::<Vec<_>>(),
            "origins": Value::Object(origins_json),
            "config_vdf": config_vdf_field,
            "config_vdf_error": config_vdf_error,
            "missing": missing_sorted,
        });
        let plan_obj = json!({
            "appid": appid,
            "package": pkg.root,
            "dest": dest,
            "depots": depots_json,
            "manifest_files": Value::Object(manifest_files_json),
            "keys": keys_json,
            "estimated_bytes": total,
            "login": a.login,
        });
        let doc = json!({"plan": plan_obj});
        let mut text = String::new();
        py_json(&doc, 2, 0, &mut text);
        out_text(&text);
    }

    if a.dry_run {
        note(quiet, "--dry-run: stopping before the download");
        return ExitCode::SUCCESS;
    }
    if let Err(message) = free_space_check(&dest, total, quiet) {
        error(&message);
        return ExitCode::from(1);
    }

    let _ = if a.login {
        creds_login
    } else {
        Credentials::anonymous_credentials()
    };
    if !a.login {
        note(
            quiet,
            "downloading anonymously with depot keys, like LuaTools (--login to use the account instead)",
        );
    }

    let mut keys_dir_guard: Option<TempDir> = None;
    let mut keys_path: Option<PathBuf> = None;
    if !keys_map.is_empty() {
        let guard = match mkdtemp("zakuro-keys-") {
            Ok(guard) => guard,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        let path = guard.0.join("depotkeys.txt");
        let lines: Vec<String> = keys_map
            .iter()
            .map(|(depot, key)| format!("{depot};{key}"))
            .collect();
        match depotdownloader_rs::port::write_keys_file(path, lines) {
            Ok(written) => keys_path = Some(written),
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        }
        keys_dir_guard = Some(guard);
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
    if a.all_platforms {
        extra.push("-all-platforms".to_string());
    }
    if !raw_cell.is_empty() {
        extra.push("-cellid".to_string());
        extra.push(raw_cell.clone());
    }
    if a.lancache {
        extra.push("-use-lancache".to_string());
    }
    let exe = if a.depotdownloader_exe.trim().is_empty() {
        None
    } else {
        Some(vec![expand_user(a.depotdownloader_exe.trim())])
    };
    let app_token = plan_map
        .as_ref()
        .and_then(|attrs| attrs.get("tokens"))
        .and_then(Value::as_object)
        .and_then(|map| map.get(&appid.to_string()))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    rule(quiet, "downloading");
    let mut results: Vec<Value> = Vec::new();
    let mut failed = 0i64;
    let mut resuming = holds_game_files(Path::new(&dest));
    let mut built_by_manifest: std::collections::BTreeMap<i64, String> =
        std::collections::BTreeMap::new();
    let total_depots = depots.len();
    for (offset, entry) in resolved.iter().filter(|r| r.fetchable()).enumerate() {
        let index = offset + 1;
        note(
            quiet,
            &format!(
                "[{index}/{total_depots}] depot {} manifest {}{}",
                entry.depot,
                entry.manifest,
                if resuming {
                    "  (resuming, validating first)"
                } else {
                    ""
                }
            ),
        );
        let sidecar = files.get(&entry.depot).cloned();
        let sidecar_name = sidecar
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let log_to = join_path(
            &join_path(&root, "logs"),
            &format!("luatools-{appid}-{}.log", entry.depot),
        );
        let marker = depot_marker(
            entry.depot,
            entry.manifest,
            &branch,
            0,
            &names_map(entry.depot),
        );
        let result = depotdownloader_rs::port::download_depot(
            appid,
            marker,
            PathBuf::from(&dest),
            depotdownloader_rs::port::DownloadOptions {
                branch: branch.clone(),
                exe: exe.clone(),
                max_threads: threads,
                validate: a.validate || resuming,
                filelist: String::new(),
                language: String::new(),
                log_to,
                estimate: 0,
                manifest_files: None,
                keys_file: keys_path.clone(),
                app_token: app_token.clone(),
                extra: extra.clone(),
            },
            sidecar.clone(),
            None,
            None,
        );
        let result = match result {
            Ok(result) => result,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        let result_dict = result.to_dict();
        let mut entry_json = result_dict.clone();
        if let Some(obj) = entry_json.as_object_mut() {
            obj.insert("why".to_string(), Value::String(entry.why.clone()));
        }
        results.push(entry_json);
        if let Ok(Value::Object(map)) =
            depotdownloader_rs::port::manifest_dates(result.all_lines.clone())
            && let Some(pairs) = map.get("$dict").and_then(Value::as_array)
        {
            for pair in pairs {
                if let Some(items) = pair.as_array()
                    && let (Some(m), Some(date)) = (items.first(), items.get(1))
                {
                    let m = as_i64(m);
                    if let Some(d) = date.as_str() {
                        built_by_manifest.insert(m, d.to_string());
                    }
                }
            }
        }
        resuming = true;
        if !result.ok {
            failed += 1;
            error(&format!(
                "depot {}: {}",
                entry.depot,
                if result.refused.is_empty() {
                    format!("exited {}", result.code)
                } else {
                    result.refused.clone()
                }
            ));
            let refused_credential = sidecar.is_some()
                && depotdownloader_rs::port::refused_a_credential(result_dict.clone())
                    .unwrap_or(false);
            if refused_credential {
                let carries = if plan_map
                    .as_ref()
                    .and_then(|attrs| attrs.get("tokens"))
                    .and_then(Value::as_object)
                    .and_then(|map| map.get(&appid.to_string()))
                    .is_some()
                {
                    "a"
                } else {
                    "no"
                };
                error(&format!(
                    "depot {}: a manifest file was handed to the downloader ({sidecar_name}), so the manifest request code was never asked for. What Steam refused is the app access token, which a manifest file does not supply -- this lua pins manifest {} and carries {carries} token for app {appid}. If this depot needs one, it has to come from the lua via addtoken(); owning the game is not the question being asked here.",
                    entry.depot, entry.manifest
                ));
            }
            let tail_lines: Vec<&str> = result.tail.lines().collect();
            for line in &tail_lines[tail_lines.len().saturating_sub(6)..] {
                note(quiet, &format!("  {line}"));
            }
            if result.cancelled || !a.keep_going {
                break;
            }
            continue;
        }
        let empty_reason =
            if result.ok && result.bytes_on_disk == 0 && !holds_game_files(Path::new(&dest)) {
                if missing.contains(&entry.depot) {
                    Some("no key for an encrypted depot, so there was nothing to write".to_string())
                } else {
                    Some("it wrote nothing".to_string())
                }
            } else {
                None
            };
        if let Some(empty) = empty_reason {
            failed += 1;
            error(&format!(
                "depot {}: exited {} and fetched nothing -- {empty}. Nothing was downloaded; this is not a success.",
                entry.depot, result.code
            ));
            let tail_lines: Vec<&str> = result.tail.lines().collect();
            for line in &tail_lines[tail_lines.len().saturating_sub(6)..] {
                note(quiet, &format!("  {line}"));
            }
            if !a.keep_going {
                break;
            }
        }
    }

    if want_json {
        let doc = json!({
            "appid": appid,
            "dest": dest,
            "depots": results,
            "failed": failed,
            "ok": failed == 0,
        });
        let mut text = String::new();
        py_json(&doc, 2, 0, &mut text);
        out_text(&text);
    }
    if failed > 0 {
        return ExitCode::from(2);
    }

    // ---- record which build this is
    let mut by_manifest: std::collections::BTreeMap<i64, Value> = std::collections::BTreeMap::new();
    for result in &results {
        if let Some(manifests) = result.get("manifests").and_then(Value::as_object) {
            for manifest in manifests.values() {
                by_manifest.insert(as_i64(manifest), result.clone());
            }
        }
    }
    let mut entry_rows: Vec<Value> = Vec::new();
    let mut transferred: i64 = 0;
    let mut used_depots: std::collections::BTreeSet<i64> = std::collections::BTreeSet::new();
    for entry in resolved.iter().filter(|r| r.fetchable()) {
        let result = by_manifest.get(&entry.manifest).cloned();
        let mut size = 0i64;
        if let Some(path) = files.get(&entry.depot)
            && let Some(header) = manifest_info(path)
        {
            size = manifest_field(&header, "size_on_disk");
        }
        if size == 0 {
            size = result
                .as_ref()
                .and_then(|r| r.get("bytes_on_disk"))
                .map(as_i64)
                .unwrap_or(0);
        }
        let built = built_by_manifest
            .get(&entry.manifest)
            .cloned()
            .unwrap_or_default();
        let name = names_map(entry.depot);
        let source = result
            .as_ref()
            .and_then(|r| r.get("why"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        used_depots.insert(entry.depot);
        transferred += result
            .as_ref()
            .and_then(|r| r.get("transferred"))
            .map(as_i64)
            .unwrap_or(0);
        entry_rows.push(json!({
            "depot_id": entry.depot,
            "manifest_id": entry.manifest,
            "size_on_disk": size,
            "built": built,
            "name": name,
            "source": source,
        }));
    }
    let mut by_origin: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    for (depot, origin) in &origins_map {
        if used_depots.contains(depot) {
            *by_origin.entry(origin.clone()).or_insert(0) += 1;
        }
    }
    let dir_total = steamcmd_rs::port::dir_size(PathBuf::from(&dest)).unwrap_or(0);
    let fetched_at = crate::engine::glue::now_iso_utc();
    let entry_markers: Vec<Value> = entry_rows
        .iter()
        .map(|row| {
            json!({
                "$object": "DepotEntry",
                "attrs": {
                    "depot_id": row["depot_id"],
                    "manifest_id": row["manifest_id"],
                    "size_on_disk": row["size_on_disk"],
                    "built": row["built"],
                    "name": row["name"],
                    "source": row["source"],
                }
            })
        })
        .collect();
    let entry_dicts: Vec<Value> = entry_rows
        .iter()
        .map(|row| {
            json!({
                "depot": row["depot_id"],
                "manifest": row["manifest_id"],
                "size_on_disk": row["size_on_disk"],
                "built": row["built"],
                "name": row["name"],
                "source": row["source"],
            })
        })
        .collect();
    let key_origins: Map<String, Value> = by_origin
        .iter()
        .map(|(origin, count)| (origin.clone(), Value::from(*count)))
        .collect();
    let record_name = info_name.clone();
    let record = json!({
        "$object": "Record",
        "attrs": {
            "appid": appid,
            "name": record_name,
            "branch": branch,
            "buildid": info_buildid,
            "fetched_at": fetched_at,
            "dest": dest,
            "depots": entry_markers,
            "size_on_disk": dir_total,
            "transferred": transferred,
            "key_origins": Value::Object(key_origins.clone()),
            "tool_version": "0.1.0",
        }
    });
    match buildinfo_rs::port::write(Value::String(dest.clone()), record) {
        Ok(written) => {
            let file_name = written
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let manifests: Vec<String> = entry_rows
                .iter()
                .take(4)
                .map(|row| as_i64(&row["manifest_id"]).to_string())
                .collect();
            note(
                quiet,
                &format!(
                    "wrote {file_name}: {appid}, {} depot(s), manifest {}",
                    entry_rows.len(),
                    manifests.join(", ")
                ),
            );
            let library_entry = json!({
                "$object": "Entry",
                "attrs": {
                    "appid": appid,
                    "name": record_name,
                    "dest": dest,
                    "branch": branch,
                    "fetched_at": fetched_at,
                    "tool_version": "0.1.0",
                    "size_on_disk": dir_total,
                    "transferred": transferred,
                    "key_origins": Value::Object(key_origins),
                    "depots": entry_dicts,
                    "buildid": info_buildid,
                    "build_source": "none",
                    "fix": Value::Object(Map::new()),
                    "status": Value::Object(Map::new()),
                }
            });
            match library_rs::port::append_checked(library_entry) {
                Ok((_, Some(warning))) => warn(&warning),
                Ok((_, None)) => {}
                Err(error_message) => {
                    warn(&format!(
                        "could not append to the build history: {error_message}. The download and its own record are unaffected."
                    ));
                }
            }
        }
        Err(error_message) => {
            warn(&format!(
                "could not write the build record {dest}/Zakuinfo.txt: {error_message}. The download is unaffected; only the note saying which build it is."
            ));
        }
    }

    note(quiet, &format!("done: {} in {dest}", human(dir_total)));
    drop(keys_dir_guard);
    ExitCode::SUCCESS
}

pub fn run(command: &str, matches: &ArgMatches) -> ExitCode {
    if command == "luatools" {
        return run_luatools(matches);
    }
    let mut want_json = matches.get_count("json") > 0;
    let mut quiet = matches.get_count("quiet") > 0;
    let mut help = matches.get_count("help") > 0;
    let mut file: Option<OsString> = None;
    let mut unknown: Vec<String> = Vec::new();

    for arg in matches.get_many::<OsString>("args").into_iter().flatten() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "--json" => want_json = true,
            "--quiet" => quiet = true,
            "-h" | "--help" => help = true,
            other if other.starts_with('-') => unknown.push(other.to_string()),
            _ => {
                if file.is_some() {
                    unknown.push(text.to_string());
                } else {
                    file = Some(arg.clone());
                }
            }
        }
    }

    if help {
        return show_help("describe");
    }
    if !unknown.is_empty() {
        return unrecognized(&unknown.join(" "));
    }
    let Some(file) = file else {
        return usage_error(
            "describe",
            "zaku describe",
            "the following arguments are required: file",
        );
    };
    let raw = file.to_string_lossy();
    let expanded = expand_user(&raw);
    let display = path_display(&expanded);
    let target = Path::new(&expanded);

    note(quiet, "zaku 0.1.0 -- 0s");
    rule(quiet, "reading");

    if !target.is_file() {
        error(&format!("no such file: {display}"));
        return ExitCode::from(1);
    }
    let lower = target
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if lower.ends_with(".manifest") || manifest_name(&lower) {
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let pair = match luatools_rs::port::from_manifest_name(name.clone()) {
            Ok(value) => value,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        let parts = pair
            .get("$tuple")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let depot = parts.first().and_then(Value::as_i64).unwrap_or(0);
        let manifest = parts.get(1).and_then(Value::as_i64).unwrap_or(0);
        let mut appid = 0i64;
        let parent_dir = target
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        {
            let mut siblings: Vec<(String, String)> = Vec::new();
            if let Ok(entries) = std::fs::read_dir(parent_dir) {
                for entry in entries.flatten() {
                    let file = entry.file_name().to_string_lossy().to_string();
                    if file.to_lowercase().ends_with(".lua") {
                        siblings.push((file, entry.path().to_string_lossy().to_string()));
                    }
                }
            }
            siblings.sort_by_key(|(name, _)| name.to_lowercase());
            for (_, path) in siblings {
                match luatools_rs::port::read_lua(Value::String(path), 0) {
                    Ok(plan) => {
                        let found = plan
                            .get("attrs")
                            .and_then(|attrs| attrs.get("appid"))
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        if found != 0 {
                            appid = found;
                        }
                    }
                    Err(message) => {
                        if message.starts_with("OSError") {
                            continue;
                        }
                        error(&message);
                        return ExitCode::from(1);
                    }
                }
            }
        }
        note(
            quiet,
            &format!(
                "app {}  depot {depot}  manifest {manifest}",
                if appid == 0 {
                    "(unknown)".to_string()
                } else {
                    appid.to_string()
                }
            ),
        );
        note(quiet, &format!("  from   {name} (contents not parsed)"));
        if want_json {
            let mut depots = Map::new();
            depots.insert(depot.to_string(), json!(manifest));
            let mut plan = Map::new();
            plan.insert("appid".to_string(), json!(appid));
            plan.insert("depots".to_string(), Value::Object(depots));
            plan.insert("unpinned".to_string(), json!([]));
            plan.insert("source".to_string(), Value::String(display.clone()));
            plan.insert(
                "note".to_string(),
                Value::String(
                    "depot and manifest read from the filename; the file contents are not parsed"
                        .to_string(),
                ),
            );
            match serde_json::to_string_pretty(&Value::Object(plan)) {
                Ok(text) => out_text(&text),
                Err(message) => {
                    error(&message.to_string());
                    return ExitCode::from(1);
                }
            }
        }
        return ExitCode::SUCCESS;
    }

    let read = match luatools_rs::port::read_lua(Value::String(expanded.clone()), 0) {
        Ok(value) => value,
        Err(message) => {
            error(&message);
            return ExitCode::from(1);
        }
    };
    let Some(plan) = read.get("attrs").and_then(Value::as_object) else {
        error("ValueError: read_lua returned no Lua");
        return ExitCode::from(1);
    };

    let appid = plan.get("appid").and_then(Value::as_i64).unwrap_or(0);
    let depots = plan.get("depots").and_then(Value::as_object);
    let unpinned: Vec<i64> = plan
        .get("unpinned")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    let mut unpinned_sorted = unpinned.clone();
    unpinned_sorted.sort_unstable();
    let keys = plan.get("keys").and_then(Value::as_object);
    let hashes_count = plan
        .get("hashes")
        .and_then(Value::as_object)
        .map(Map::len)
        .unwrap_or(0);
    let tokens = plan.get("tokens").and_then(Value::as_object);
    let unknown: Vec<String> = plan
        .get("unknown")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    if appid == 0 && depots.is_none_or(Map::is_empty) {
        error(&format!(
            "{display} names no app and no depots. If it is a lua file, it needs at least an addappid() line."
        ));
        return ExitCode::from(1);
    }

    let mut bits = vec![format!(
        "app {}",
        if appid == 0 {
            "(none)".to_string()
        } else {
            appid.to_string()
        }
    )];
    if let Some(map) = depots {
        for d in sorted_i64_keys(map) {
            let Some(m) = map.get(&d.to_string()).and_then(Value::as_i64) else {
                continue;
            };
            let mark = if keys.is_some_and(|k| k.contains_key(&d.to_string())) {
                " (encrypted, key present)"
            } else {
                ""
            };
            bits.push(format!("depot {d} manifest {m}{mark}"));
        }
    }
    if !unpinned_sorted.is_empty() {
        let list = unpinned_sorted
            .iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        bits.push(format!("unpinned: {list}"));
    }
    if let Some(map) = tokens
        && !map.is_empty()
    {
        let list = sorted_i64_keys(map)
            .iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        bits.push(format!("token for app {list}"));
    }
    for line in bits.join("; ").split("; ") {
        note(quiet, &format!("  {line}"));
    }
    if hashes_count > 0 {
        note(
            quiet,
            &format!("{hashes_count} content hash(es) recorded, not verified"),
        );
    }
    if !unknown.is_empty() {
        let mut names: Vec<String> = unknown.clone();
        names.sort();
        names.dedup();
        warn(&format!(
            "unrecognised directive(s), which may change the plan: {}",
            names.join(", ")
        ));
    }
    let fetch_args = depots
        .map(|map| {
            sorted_i64_keys(map)
                .into_iter()
                .filter_map(|d| {
                    map.get(&d.to_string())
                        .and_then(Value::as_i64)
                        .map(|m| format!("--depot {d}:{m}"))
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let app_text = if appid == 0 {
        "<appid>".to_string()
    } else {
        appid.to_string()
    };
    note(
        quiet,
        &format!("to fetch: zaku depots {app_text} {}", fetch_args.trim()),
    );

    if want_json {
        let payload = plan_json(plan);
        match serde_json::to_string_pretty(&payload) {
            Ok(text) => out_text(&text),
            Err(message) => {
                error(&message.to_string());
                return ExitCode::from(1);
            }
        }
    }
    ExitCode::SUCCESS
}
