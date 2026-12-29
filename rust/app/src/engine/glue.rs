//! Pure helpers behind the `FetchHost` adapter: turn the parsed lua, app info
//! and provider package into the planner's inputs, resolve keys, build records
//! and library entries. The clock-free parts live here so the adapter in
//! `engine.rs` stays thin.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fetch_rs::port::{DepotReport, KeyView, Options, Outcome, PackageInfo, PlanView};
use plan_rs::planner::{
    self, AppDepot, AppInfoLite, KeyResolution, LuaInput, ManifestHeader, Plan, PlanOptions,
    PlanPackage,
};
use serde_json::{Map, Value, json};

use crate::units::common::{expand_user, note, warn};

/// Keys for one resolution, with what the planner and the record need.
#[derive(Clone, Debug, Default)]
pub struct KeyResult {
    pub keys: BTreeMap<i64, String>,
    pub origins: BTreeMap<i64, String>,
    pub states: BTreeMap<i64, String>,
    pub config_vdf_error: String,
    pub missing: Vec<i64>,
}

fn attrs<'a>(value: &'a Value, class: &str) -> Option<&'a Map<String, Value>> {
    let object = value.as_object()?;
    if object.get("$object").and_then(Value::as_str) == Some(class) {
        object.get("attrs").and_then(Value::as_object)
    } else {
        None
    }
}

fn json_i64(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        Some(Value::Object(o)) => o
            .get("$int")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        _ => 0,
    }
}

fn json_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn json_bool(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        _ => false,
    }
}

fn depot_map(value: Option<&Value>) -> BTreeMap<i64, i64> {
    let mut out = BTreeMap::new();
    let Some(Value::Object(map)) = value else {
        return out;
    };
    for (key, item) in map {
        if let Ok(depot) = key.parse::<i64>() {
            out.insert(depot, json_i64(Some(item)));
        }
    }
    out
}

fn key_map(value: Option<&Value>) -> BTreeMap<i64, String> {
    let mut out = BTreeMap::new();
    let Some(Value::Object(map)) = value else {
        return out;
    };
    for (key, item) in map {
        if let Ok(depot) = key.parse::<i64>() {
            let text = attrs(item, "DepotKey")
                .map(|a| json_text(a.get("key")))
                .unwrap_or_else(|| json_text(Some(item)));
            out.insert(depot, text);
        }
    }
    out
}

fn text_map(value: Option<&Value>) -> BTreeMap<i64, String> {
    let mut out = BTreeMap::new();
    let Some(Value::Object(map)) = value else {
        return out;
    };
    for (key, item) in map {
        if let Ok(depot) = key.parse::<i64>() {
            out.insert(depot, json_text(Some(item)));
        }
    }
    out
}

/// The parsed `LuaPlan` marker, as the planner's `LuaInput`.
pub fn lua_input(parsed: &Value) -> LuaInput {
    let Some(a) = attrs(parsed, "LuaPlan") else {
        return LuaInput::default();
    };
    let unpinned = a
        .get("unpinned")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(|v| json_i64(Some(v))).collect())
        .unwrap_or_default();
    LuaInput {
        appid: json_i64(a.get("appid")),
        depots: depot_map(a.get("depots")),
        disabled_depots: depot_map(a.get("disabled_depots")),
        keys: key_map(a.get("keys")),
        hashes: text_map(a.get("hashes")),
        disabled_keys: key_map(a.get("disabled_keys")),
        tokens: text_map(a.get("tokens")),
        names: text_map(a.get("names")),
        sizes: depot_map(a.get("sizes")),
        unpinned,
    }
}

/// `app_info.AppInfo`, narrowed to what `_depots` and `_public_manifests` read.
pub fn app_info_lite(info: &Value) -> Option<AppInfoLite> {
    let a = attrs(info, "AppInfo")?;
    let mut depots = Vec::new();
    let mut latest: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
    if let Some(items) = a.get("depots").and_then(Value::as_array) {
        for item in items {
            let Some(da) = attrs(item, "Depot") else {
                continue;
            };
            let depot_id = json_i64(da.get("depot_id"));
            depots.push(AppDepot {
                depot_id,
                name: json_text(da.get("name")),
                oslist: json_text(da.get("oslist")),
                language: json_text(da.get("language")),
                content_below_threshold: json_bool(da.get("content_below_threshold")),
            });
            let manifest_id = json_i64(da.get("manifest_id"));
            let index = json_i64(da.get("index"));
            match latest.get(&depot_id) {
                Some((current_index, _)) if *current_index >= index => {}
                _ => {
                    latest.insert(depot_id, (index, manifest_id));
                }
            }
        }
    }
    let public_manifests = latest
        .into_iter()
        .map(|(depot, (_, manifest))| (depot, manifest))
        .collect();
    Some(AppInfoLite {
        depots,
        public_manifests,
    })
}

/// `keys.from_lua` indexes depots as ints; the parsed LuaPlan keeps them as
/// object keys, so hand it a `$dict` with numeric depots.
fn normalize_lua_keys(parsed: &Value) -> Value {
    let mut value = parsed.clone();
    let Some(attrs) = value.get_mut("attrs").and_then(Value::as_object_mut) else {
        return value;
    };
    for field in ["keys", "disabled_keys"] {
        let pairs: Vec<Value> = match attrs.get(field) {
            Some(Value::Object(map)) => map
                .iter()
                .filter_map(|(depot, item)| {
                    depot.parse::<i64>().ok().map(|d| json!([d, item.clone()]))
                })
                .collect(),
            _ => continue,
        };
        attrs.insert(field.to_string(), json!({"$dict": pairs}));
    }
    value
}

fn resolve_raw(
    package: &PackageInfo,
    options: &Options,
    parsed: Option<&Value>,
    wanted: Vec<i64>,
) -> KeyResult {
    let keys_file = if !options.keys_file.trim().is_empty() {
        options.keys_file.clone()
    } else {
        package
            .keys_file
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let input = keys_rs::resolve::ResolveInput {
        lua: parsed.map(normalize_lua_keys),
        keys_file,
        depotkey: options.depotkey.clone(),
        wanted,
        config_vdf: options.config_vdf.clone(),
        use_config_vdf: options.use_config_vdf,
        use_keydb: options.use_keydb,
        use_manifesthub: options.use_manifesthub,
        allow_suspect: options.allow_suspect,
    };
    let outcome = keys_rs::resolve::resolve(&input, None);
    let quiet = fetch_rs::port::is_quiet();
    for line in &outcome.notes {
        note(quiet, line);
    }
    for warning in &outcome.warnings {
        warn(warning);
    }
    KeyResult {
        keys: outcome.keys,
        origins: outcome.origins,
        states: outcome.states,
        config_vdf_error: outcome.config_vdf_error,
        missing: outcome.missing,
    }
}

/// The key step without the `--depotkey` attach: `run_one` attaches it once.
pub fn resolve_raw_for_host(
    package: &PackageInfo,
    options: &Options,
    parsed: Option<&Value>,
    wanted: Vec<i64>,
) -> KeyResult {
    resolve_raw(package, options, parsed, wanted)
}

/// `keys.attach_flag_key`: attach `--depotkey` to the one depot that can want it.
pub fn attach_flag_key(result: &mut KeyResult, key: &str, depots: &[i64], quiet: bool) {
    let key = key.trim();
    if key.is_empty() || depots.is_empty() {
        return;
    }
    if depots.len() != 1 {
        let first: Vec<String> = depots.iter().take(6).map(i64::to_string).collect();
        warn(&format!(
            "--depotkey was not used: {} depots could want it ({})",
            depots.len(),
            first.join(", ")
        ));
        return;
    }
    let depot = depots[0];
    if result.keys.contains_key(&depot)
        && result.states.get(&depot).map(String::as_str) == Some("ok")
    {
        return;
    }
    result.keys.insert(depot, key.to_string());
    result.origins.insert(depot, "--depotkey".to_string());
    result.states.insert(depot, "ok".to_string());
    result.missing.retain(|d| *d != depot);
    note(
        quiet,
        &format!("depot {depot}: using the key given on the command line"),
    );
}

/// `run_one` keeps `keys` and `origins`; the planner wants the full state.
pub fn key_view(result: &KeyResult, options: &Options) -> KeyView {
    let mut keys = BTreeMap::new();
    for (depot, key) in &result.keys {
        let state = result.states.get(depot).map(String::as_str).unwrap_or("");
        let usable = state == "ok"
            || state == "corroborated"
            || (options.allow_suspect && state == "suspect");
        if usable {
            keys.insert(*depot, key.clone());
        }
    }
    KeyView {
        keys,
        origins: result.origins.clone(),
    }
}

/// `entitlement.ensure` through `_try_entitlement`.
pub fn ensure_entitlement(package: &PackageInfo, options: &Options) -> String {
    if options.entitlement_mode == "off" {
        return "skipped (--entitlement off)".to_string();
    }
    let mut manifests = Map::new();
    for (depot, path) in &package.manifests {
        manifests.insert(
            depot.to_string(),
            Value::String(path.to_string_lossy().into_owned()),
        );
    }
    let lua_value = match &package.lua {
        Some(path) => Value::String(path.to_string_lossy().into_owned()),
        None => Value::Null,
    };
    let value = json!({
        "$object": "Package",
        "attrs": {
            "appid": package.appid,
            "lua": lua_value,
            "manifests": Value::Object(manifests),
        }
    });
    let install_missing = options.entitlement_mode == "on";
    match entitlement_rs::port::ensure(value, install_missing, options.steam_root.clone()) {
        Ok(result) => {
            let tuple = result.get("$tuple").and_then(Value::as_array);
            tuple
                .and_then(|a| a.get(1))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        }
        Err(message) => message,
    }
}

/// `fetch.manifest_listing`: a depot's file listing from its sidecar, the cache
/// or the manifest route.
fn read_listing(
    depot: i64,
    manifest: i64,
    key_hex: &str,
    out: &str,
    sidecars: &BTreeMap<i64, PathBuf>,
    source: &str,
    app_id: i64,
) -> Result<(Vec<String>, String), String> {
    let mut raw: Vec<u8> = Vec::new();
    let mut where_from = String::new();
    if let Some(sidecar) = sidecars.get(&depot) {
        let beside = PathBuf::from(expand_user(&sidecar.to_string_lossy()));
        if beside.is_file() {
            let body = std::fs::read(&beside).unwrap_or_default();
            if !body.is_empty() {
                let name = beside
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let agrees = manifest_rs::port::matches(
                    Value::String(beside.to_string_lossy().into_owned()),
                    Value::from(depot),
                    Value::from(manifest),
                )
                .unwrap_or(false);
                if agrees {
                    raw = body;
                    where_from = format!("package {name}");
                } else {
                    warn(&format!(
                        "{name} does not describe depot {depot} manifest {manifest}; not using it"
                    ));
                }
            }
        }
    }
    if raw.is_empty() && !out.is_empty() {
        let name = cdn_rs::port::manifest_name(depot, manifest)?;
        let local = Path::new(&expand_user(out)).join(&name);
        if local.is_file() {
            let body = std::fs::read(&local).unwrap_or_default();
            if !body.is_empty() {
                raw = body;
                where_from = format!("sidecar {name}");
            }
        }
    }
    if raw.is_empty() {
        let fetched = fetch_rs::port::fetch_manifest(
            depot,
            manifest,
            out.to_string(),
            source.to_string(),
            app_id,
        )?;
        let tuple = fetched.get("$tuple").and_then(Value::as_array);
        let first = tuple.and_then(|a| a.first());
        let where_ = tuple
            .and_then(|a| a.get(1))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if let Some(Value::Object(object)) = first
            && let Some(bytes) = object.get("$bytes").and_then(Value::as_array)
        {
            raw = bytes
                .iter()
                .filter_map(|v| v.as_u64().map(|n| n as u8))
                .collect();
            where_from = where_;
        }
    }
    if raw.is_empty() {
        return Ok((
            Vec::new(),
            format!("no manifest for depot {depot} manifest {manifest}"),
        ));
    }
    let scan = cdn_rs::port::parse_manifest(raw, key_hex.to_string())?;
    let value = scan.to_value();
    let entries = value
        .get(0)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if entries.is_empty() {
        let why = value
            .get(1)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        return Ok((Vec::new(), why));
    }
    Ok((entries.keys().cloned().collect(), where_from))
}

fn read_header(path: &Path) -> Option<ManifestHeader> {
    let info = manifest_rs::port::read(Value::String(path.to_string_lossy().into_owned()))
        .ok()
        .flatten()?;
    Some(ManifestHeader {
        size_on_disk: json_i64(info.get("size_on_disk")),
        filenames_encrypted: json_bool(info.get("filenames_encrypted")),
    })
}

/// What `fetch.build` adds from the package itself.
#[derive(Clone, Debug, Default)]
pub struct PlanInputs {
    pub parsed: Value,
    pub sidecars: BTreeMap<i64, i64>,
    pub notes: Vec<String>,
}

/// `fetch.build`: the planner, fed with the package, keys, app info and listing.
pub fn build_plan(
    package: &PackageInfo,
    options: &Options,
    app_info: Option<&Value>,
    inputs: &PlanInputs,
    quiet: bool,
) -> Result<Plan, String> {
    let lua = lua_input(&inputs.parsed);
    let lua_depots: BTreeSet<i64> = lua.depot_ids().into_iter().collect();
    let lite = app_info.and_then(app_info_lite);

    let mut wanted: BTreeSet<i64> = inputs.sidecars.keys().copied().collect();
    wanted.extend(lua_depots.iter().copied());
    let mut keys = resolve_raw(
        package,
        options,
        Some(&inputs.parsed),
        wanted.into_iter().collect(),
    );
    let info_depots: BTreeSet<i64> = lite
        .as_ref()
        .map(|info| info.depots.iter().map(|d| d.depot_id).collect())
        .unwrap_or_default();
    let flagged: Vec<i64> = info_depots.intersection(&lua_depots).copied().collect();
    attach_flag_key(&mut keys, &options.depotkey, &flagged, quiet);

    let plan_package = PlanPackage {
        appid: package.appid,
        name: package.name.clone(),
        source: package.source.clone(),
        lua,
        manifests: package.manifests.clone(),
        sidecars: inputs.sidecars.clone(),
        keys_file: package
            .keys_file
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        notes: inputs.notes.clone(),
    };
    let plan_options = PlanOptions {
        os_target: options.os_target.clone(),
        branch: options.branch.clone(),
        only: options.only.clone(),
        exclude: options.exclude.clone(),
        include_language: options.include_language,
    };
    let out = options.out.clone();
    let sidecars = package.manifests.clone();
    let source = options.manifest_source.clone();
    let app_id = package.appid;
    let listing =
        move |depot: i64, manifest: i64, key: &str| -> Result<(Vec<String>, String), String> {
            if out.is_empty() {
                return Ok((Vec::new(), "no --out, so no manifest".to_string()));
            }
            read_listing(depot, manifest, key, &out, &sidecars, &source, app_id)
        };
    let header = |path: &Path| read_header(path);

    let resolution = KeyResolution {
        keys: keys.keys.clone(),
        origins: keys.origins.clone(),
        states: keys.states.clone(),
        config_vdf_error: keys.config_vdf_error.clone(),
    };
    Ok(planner::build_plan(
        &plan_package,
        &plan_options,
        lite.as_ref(),
        &resolution,
        Some(&listing),
        Some(&header),
    ))
}

/// `plan.Plan`, as the orchestration reads it.
pub fn plan_view(plan: &Plan) -> PlanView {
    PlanView {
        appid: plan.appid,
        name: plan.name.clone(),
        source: plan.source.clone(),
        installdir: plan.installdir.clone(),
        os_target: plan.os_target.clone(),
        branch: plan.branch.clone(),
        total_size: plan.total_size(),
        depots: plan
            .depots
            .iter()
            .map(|d| fetch_rs::port::DepotInfo {
                depot_id: d.depot_id,
                manifest_id: d.manifest_id,
                role: d.role.clone(),
                os_match: d.os_match,
                os_evidence: d.os_evidence.clone(),
                reason: d.reason.clone(),
                superseded: d.superseded,
                key_origin: d.key_origin.clone(),
                key_state: d.key_state.clone(),
                sidecar: d.sidecar.clone(),
                size_on_disk: d.size_on_disk,
                filenames_encrypted: d.filenames_encrypted,
                skipped: d.skipped,
                skipped_reason: d.skipped_reason.clone(),
            })
            .collect(),
        fetchable: plan.fetchable().iter().map(|d| d.depot_id).collect(),
        blocked: plan.blocked().iter().map(|d| d.depot_id).collect(),
        suspect: plan.suspect().iter().map(|d| d.depot_id).collect(),
        tokens: plan.tokens.clone(),
        notes: plan.notes.clone(),
    }
}

/// Python `datetime.now(timezone.utc).isoformat()`.
pub fn now_iso_utc() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let micros = now.subsec_micros();
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    if micros == 0 {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}+00:00")
    } else {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}+00:00")
    }
}

fn depot_entry_marker(
    depot_id: i64,
    manifest_id: i64,
    size_on_disk: i64,
    built: &str,
    source: &str,
) -> Value {
    json!({
        "$object": "DepotEntry",
        "attrs": {
            "depot_id": depot_id,
            "manifest_id": manifest_id,
            "size_on_disk": size_on_disk,
            "built": built,
            "name": "",
            "source": source,
        }
    })
}

fn depot_entry_dict(
    depot_id: i64,
    manifest_id: i64,
    size_on_disk: i64,
    built: &str,
    source: &str,
) -> Value {
    json!({
        "depot": depot_id,
        "manifest": manifest_id,
        "size_on_disk": size_on_disk,
        "built": built,
        "name": "",
        "source": source,
    })
}

/// `fetch._write_record`: the folder's `Zakuinfo.txt` plus the library history line.
pub fn write_record(
    appid: i64,
    outcome: &Outcome,
    plan: &PlanView,
    keys: &KeyView,
    options: &Options,
    fetched: &BTreeMap<i64, DepotReport>,
    quiet: bool,
) {
    let mut entries: Vec<(i64, i64, i64, String, String)> = Vec::new();
    let mut transferred: i64 = 0;
    for row in &plan.depots {
        let Some(result) = fetched.get(&row.depot_id) else {
            continue;
        };
        transferred += result.transferred;
        let size = if row.size_on_disk != 0 {
            row.size_on_disk
        } else {
            result.bytes
        };
        entries.push((
            row.depot_id,
            row.manifest_id,
            size,
            result.built.clone(),
            result.manifest_source.clone(),
        ));
    }
    if entries.is_empty() {
        return;
    }
    let used: HashSet<i64> = entries.iter().map(|e| e.0).collect();
    let mut by_origin: BTreeMap<String, i64> = BTreeMap::new();
    for (depot, origin) in &keys.origins {
        if used.contains(depot) {
            *by_origin.entry(origin.clone()).or_insert(0) += 1;
        }
    }
    let fetched_at = now_iso_utc();
    let name = if !outcome.name.is_empty() {
        outcome.name.clone()
    } else {
        plan.name.clone()
    };
    let branch = if options.branch.is_empty() {
        "public".to_string()
    } else {
        options.branch.clone()
    };
    let markers: Vec<Value> = entries
        .iter()
        .map(|(d, m, s, b, src)| depot_entry_marker(*d, *m, *s, b, src))
        .collect();
    let dicts: Vec<Value> = entries
        .iter()
        .map(|(d, m, s, b, src)| depot_entry_dict(*d, *m, *s, b, src))
        .collect();
    let key_origins: Map<String, Value> = by_origin
        .iter()
        .map(|(origin, count)| (origin.clone(), Value::from(*count)))
        .collect();
    let record_attrs = json!({
        "appid": appid,
        "name": name,
        "branch": branch,
        "buildid": 0,
        "fetched_at": fetched_at,
        "dest": outcome.dest,
        "depots": markers,
        "size_on_disk": outcome.bytes_on_disk,
        "transferred": transferred,
        "key_origins": Value::Object(key_origins.clone()),
        "tool_version": "0.1.0",
    });
    let record = json!({
        "$object": "Record",
        "attrs": record_attrs,
    });
    match buildinfo_rs::port::write(Value::String(outcome.dest.clone()), record) {
        Ok(written) => {
            let file_name = written
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let manifests: Vec<String> = entries.iter().take(4).map(|e| e.1.to_string()).collect();
            note(
                quiet,
                &format!(
                    "wrote {file_name}: {appid}, {} depot(s), manifest {}",
                    entries.len(),
                    manifests.join(", ")
                ),
            );
        }
        Err(error) => {
            warn(&format!(
                "could not write the build record {}/Zakuinfo.txt: {error}. The download is unaffected; only the note saying which build it is.",
                outcome.dest
            ));
            return;
        }
    }
    let library_entry = json!({
        "$object": "Entry",
        "attrs": {
            "appid": appid,
            "name": name,
            "dest": outcome.dest,
            "branch": branch,
            "fetched_at": fetched_at,
            "tool_version": "0.1.0",
            "size_on_disk": outcome.bytes_on_disk,
            "transferred": transferred,
            "key_origins": Value::Object(key_origins),
            "depots": dicts,
            "buildid": 0,
            "build_source": "none",
            "fix": Value::Object(Map::new()),
            "status": Value::Object(Map::new()),
        }
    });
    match library_rs::port::append_checked(library_entry) {
        Ok((_, Some(warning))) => warn(&warning),
        Ok((_, None)) => {}
        Err(error) => {
            warn(&format!(
                "could not append to the build history: {error}. The download and its own record are unaffected."
            ));
        }
    }
}

/// `acf.emit_library` for `--emit library`: write the appmanifest for the plan.
pub fn write_library_entry(
    plan: &PlanView,
    _target: &Path,
    options: &Options,
) -> Result<String, String> {
    let mut depots = Map::new();
    let mut total: i64 = 0;
    for row in &plan.depots {
        if !row.skipped && row.manifest_id > 0 {
            depots.insert(row.depot_id.to_string(), Value::from(row.manifest_id));
            total += row.size_on_disk;
        }
    }
    let hint = if !options.library.trim().is_empty() {
        options.library.clone()
    } else {
        options.steam_root.clone()
    };
    let roots = acf_rs::port::library_roots(hint)?;
    let library = roots
        .first()
        .cloned()
        .unwrap_or_else(|| PathBuf::from(expand_user("~/.steam/steam")));
    let content = acf_rs::port::write_acf_content(
        plan.appid,
        plan.name.clone(),
        plan.installdir.clone(),
        "0".to_string(),
        Value::Object(depots),
        total,
        "0".to_string(),
    )?;
    let path = acf_rs::port::acf_path(library, plan.appid)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    std::fs::write(&path, content).map_err(|err| err.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}
