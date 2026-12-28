//! Glue for `zaku verify`: resolve the app, prefer the folder's own build record,
//! and check every depot against its manifest with `verify-depot-rs`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::ArgMatches;
use serde_json::{Map, Value};

use super::appinfo::{
    AppInfoView, arg_error, credentials, help_for, load_appinfo, logged_in, resolve_appid,
};
use super::common::{
    banner, error, expand_user, home_dir, join_path, norm_path, note, out_text, py_int, py_json,
    py_repr, rule, warn,
};

fn take<'a, I: Iterator<Item = &'a OsString>>(
    iter: &mut I,
    inline: Option<String>,
) -> Option<String> {
    if let Some(v) = inline {
        return Some(v);
    }
    iter.next().map(|v| v.to_string_lossy().to_string())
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

fn marker_attrs<'a>(value: &'a Value, class: &str) -> Option<&'a Map<String, Value>> {
    let object = value.as_object()?;
    if object.get("$object").and_then(Value::as_str) == Some(class) {
        object.get("attrs").and_then(Value::as_object)
    } else {
        None
    }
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

fn depot_value(depot_id: i64, manifest_id: i64, branch: &str, name: &str) -> Value {
    let mut attrs = Map::new();
    attrs.insert("depot_id".to_string(), Value::from(depot_id));
    attrs.insert("manifest_id".to_string(), Value::from(manifest_id));
    attrs.insert("branch".to_string(), Value::String(branch.to_string()));
    attrs.insert("index".to_string(), Value::from(0));
    attrs.insert("name".to_string(), Value::String(name.to_string()));
    Value::Object(Map::from_iter([
        ("$object".to_string(), Value::String("Depot".to_string())),
        ("attrs".to_string(), Value::Object(attrs)),
    ]))
}

fn find_build_record(
    folder_arg: &str,
    appid: i64,
    dest: &str,
    root: &str,
) -> (String, Option<Value>) {
    let mut seen: Vec<String> = Vec::new();
    let mut at = |folder: &str| -> Option<(String, Value)> {
        let expanded = expand_user(folder);
        let path = PathBuf::from(&expanded);
        let display = norm_path(&expanded);
        if seen.contains(&display) {
            return None;
        }
        if !path.is_dir() {
            return None;
        }
        seen.push(display.clone());
        let record = buildinfo_rs::port::read(Value::String(display.clone())).ok()??;
        Some((display, record))
    };
    if !folder_arg.is_empty()
        && let Some(found) = at(folder_arg)
    {
        return (found.0, Some(found.1));
    }
    if let Some(found) = at(dest) {
        return (found.0, Some(found.1));
    }
    let mut children: Vec<PathBuf> = std::fs::read_dir(root)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    children.sort();
    for child in children {
        if !child.is_dir() {
            continue;
        }
        let Some(text) = child.to_str() else {
            continue;
        };
        if let Some((display, record)) = at(text) {
            let recorded_appid = marker_attrs(&record, "Record")
                .map(|a| as_i64(a.get("appid").unwrap_or(&Value::Null)))
                .unwrap_or(0);
            if recorded_appid == appid {
                return (display, Some(record));
            }
        }
    }
    (dest.to_string(), None)
}

fn record_depots(record: Option<&Value>) -> Vec<(i64, i64, String)> {
    let mut out = Vec::new();
    let Some(attrs) = record.and_then(|r| marker_attrs(r, "Record")) else {
        return out;
    };
    if let Some(items) = attrs.get("depots").and_then(Value::as_array) {
        for item in items {
            let Some(da) = marker_attrs(item, "Depot") else {
                continue;
            };
            let depot_id = as_i64(da.get("depot_id").unwrap_or(&Value::Null));
            let manifest_id = as_i64(da.get("manifest_id").unwrap_or(&Value::Null));
            let name = da
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if depot_id != 0 && manifest_id != 0 {
                out.push((depot_id, manifest_id, name));
            }
        }
    }
    out
}

fn find_manifest(root: &str, dest: &str, depot_id: i64, manifest_id: i64) -> Option<PathBuf> {
    let name = format!("{depot_id}_{manifest_id}.manifest");
    let candidates = [
        join_path(&join_path(root, ".zaku"), &format!("depotcache/{name}")),
        join_path(&join_path(dest, ".zaku"), &format!("depotcache/{name}")),
        join_path(dest, &name),
        join_path(root, &name),
    ];
    candidates
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

fn report_lines(result: &Value, quiet: bool) -> Result<bool, String> {
    let mut text = String::new();
    verify_depot_rs::port::report(result.clone(), &mut text)?;
    for line in text.lines() {
        note(quiet, line);
    }
    let attrs = marker_attrs(result, "Result").ok_or("verify-depot returned no result")?;
    let total = as_i64(attrs.get("total").unwrap_or(&Value::Null));
    let present = as_i64(attrs.get("present").unwrap_or(&Value::Null));
    let why = attrs.get("why").and_then(Value::as_str).unwrap_or("");
    let wrong = attrs
        .get("wrong")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    let missing = attrs
        .get("missing")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    Ok(why.is_empty() && total > 0 && present == total && wrong == 0 && missing == 0)
}

fn native_verify(
    dest: &str,
    root: &str,
    appid: i64,
    chosen: &[Value],
    quiet: bool,
) -> Result<Option<bool>, String> {
    let mut all_present = true;
    let mut ok = true;
    let mut plan: Vec<(i64, i64, String)> = Vec::new();
    for marker in chosen {
        let Some(attrs) = marker_attrs(marker, "Depot") else {
            continue;
        };
        let depot_id = as_i64(attrs.get("depot_id").unwrap_or(&Value::Null));
        let manifest_id = as_i64(attrs.get("manifest_id").unwrap_or(&Value::Null));
        let name = attrs
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match find_manifest(root, dest, depot_id, manifest_id) {
            Some(path) => {
                let source = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let raw = std::fs::read(&path)
                    .map_err(|exc| format!("could not read {source}: {exc}"))?;
                let result = verify_depot_rs::port::check_depot(
                    PathBuf::from(dest),
                    depot_id,
                    manifest_id,
                    raw,
                    String::new(),
                    source,
                )?;
                if !report_lines(&result, quiet)? {
                    ok = false;
                }
            }
            None => {
                all_present = false;
                plan.push((depot_id, manifest_id, name));
            }
        }
    }
    if all_present {
        return Ok(Some(ok));
    }
    // A folder that holds a LuaTools package can be checked through its lua and
    // sidecars directly.
    if let Some(lua) = std::fs::read_dir(dest)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.is_file() && p.extension().is_some_and(|x| x == "lua"))
    {
        let mut text = String::new();
        let results = verify_depot_rs::port::from_package(
            PathBuf::from(dest),
            norm_path(&lua.to_string_lossy()),
            appid,
            &mut text,
        )?;
        for line in text.lines() {
            note(quiet, line);
        }
        if !results.is_empty() {
            let mut ok = true;
            for result in &results {
                if !report_lines(result, quiet)? {
                    ok = false;
                }
            }
            return Ok(Some(ok));
        }
    }
    let _ = plan;
    Ok(None)
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let mut app = String::new();
    let mut folder = String::new();
    let mut branch = String::new();
    let mut out = String::new();
    let mut depot_ids = String::new();
    let mut skip_depot = String::new();
    let mut steamcmd_exe = String::new();
    let mut steam_home = String::new();
    let mut steam_user = String::new();
    let mut steam_pass: Option<String> = None;
    let mut quiet = false;
    let mut want_json = false;
    let mut include_shared = false;
    let mut include_language = false;
    let mut want_public = false;

    let mut iter = matches.get_many::<OsString>("args").into_iter().flatten();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        if text == "-h" || text == "--help" {
            return help_for("verify");
        }
        if text.starts_with('-') {
            let name = text.split('=').next().unwrap_or("");
            let inline = text.split_once('=').map(|(_, v)| v.to_string());
            match name {
                "--quiet" => quiet = true,
                "--json" => want_json = true,
                "--include-shared" => include_shared = true,
                "--include-language" => include_language = true,
                "--public" => want_public = true,
                "--validate" | "--dry-run" | "--allow-in-steam-library" => {}
                "--folder" => match take(&mut iter, inline.clone()) {
                    Some(v) => folder = v,
                    None => {
                        return arg_error("verify", "argument --folder: expected one argument");
                    }
                },
                "--branch" => match take(&mut iter, inline.clone()) {
                    Some(v) => branch = v,
                    None => {
                        return arg_error("verify", "argument --branch: expected one argument");
                    }
                },
                "--out" => match take(&mut iter, inline.clone()) {
                    Some(v) => out = v,
                    None => return arg_error("verify", "argument --out: expected one argument"),
                },
                "--depot-ids" => match take(&mut iter, inline.clone()) {
                    Some(v) => depot_ids = v,
                    None => {
                        return arg_error("verify", "argument --depot-ids: expected one argument");
                    }
                },
                "--skip-depot" => match take(&mut iter, inline.clone()) {
                    Some(v) => skip_depot = v,
                    None => {
                        return arg_error("verify", "argument --skip-depot: expected one argument");
                    }
                },
                "--steam-user" => match take(&mut iter, inline.clone()) {
                    Some(v) => steam_user = v,
                    None => {
                        return arg_error("verify", "argument --steam-user: expected one argument");
                    }
                },
                "--steam-pass" => match take(&mut iter, inline.clone()) {
                    Some(v) => steam_pass = Some(v),
                    None => {
                        return arg_error("verify", "argument --steam-pass: expected one argument");
                    }
                },
                "--steamcmd" => match take(&mut iter, inline.clone()) {
                    Some(v) => steamcmd_exe = v,
                    None => {
                        return arg_error("verify", "argument --steamcmd: expected one argument");
                    }
                },
                "--steam-home" => match take(&mut iter, inline.clone()) {
                    Some(v) => steam_home = v,
                    None => {
                        return arg_error("verify", "argument --steam-home: expected one argument");
                    }
                },
                "--depotdownloader" | "--manifest-source" | "--provider" | "--os" | "--osarch"
                | "--manifest" | "--depot" | "--max-threads" | "--max-downloads"
                | "--connections" => {
                    if take(&mut iter, inline.clone()).is_none() {
                        return arg_error(
                            "verify",
                            &format!("argument {name}: expected one argument"),
                        );
                    }
                }
                "--max-running" => {
                    let Some(v) = take(&mut iter, inline.clone()) else {
                        return arg_error(
                            "verify",
                            "argument --max-running: expected one argument",
                        );
                    };
                    if py_int(&v).is_none() {
                        return arg_error(
                            "verify",
                            &format!("argument --max-running: invalid int value: '{v}'"),
                        );
                    }
                }
                other => {
                    return arg_error("verify", &format!("unrecognized arguments: {other}"));
                }
            }
            continue;
        }
        if app.is_empty() {
            app = text;
        } else {
            return arg_error("verify", &format!("unrecognized arguments: {text}"));
        }
    }

    let Some(home) = home_dir() else {
        error("cannot determine the home directory");
        return ExitCode::from(1);
    };
    let root = if out.is_empty() {
        join_path(&home, "zakuro-depots")
    } else {
        norm_path(&expand_user(&out))
    };
    let creds = credentials(&steam_user, steam_pass.as_deref());
    banner(quiet);
    logged_in(&creds, quiet);

    rule(quiet, "resolving");
    let query = app.trim();
    if query.is_empty() && folder.is_empty() {
        error(
            "cannot work out which app '' is. Pass a numeric app id, or --folder with a directory the game is in.",
        );
        return ExitCode::from(1);
    }
    let (appid, _name) = match resolve_appid(query, &folder, quiet) {
        Ok(found) => found,
        Err(message) => {
            error(&message);
            return ExitCode::from(1);
        }
    };

    let branch = if branch.is_empty() {
        "public".to_string()
    } else {
        branch
    };
    let explicit = !depot_ids.trim().is_empty() || !skip_depot.trim().is_empty();

    let fallback = match appinfo_rs::port::destination(
        Value::String(root.clone()),
        appid,
        String::new(),
        String::new(),
    ) {
        Ok(Value::String(folder)) => join_path(&root, &folder),
        _ => join_path(&root, &format!("app_{appid}")),
    };
    let (mut dest, recorded) = find_build_record(&folder, appid, &fallback, &root);
    let from_record = record_depots(recorded.as_ref());
    let use_record = !from_record.is_empty() && !explicit;

    let mut info: Option<AppInfoView> = None;
    if !use_record {
        rule(quiet, "app info");
        match load_appinfo(appid, &steamcmd_exe, &steam_home, &creds, quiet) {
            Ok(value) => info = AppInfoView::from_value(&value),
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        }
        if !from_record.is_empty() {
            note(
                quiet,
                "Zakuinfo.txt records a build, but --depot-ids / --skip-depot were given, so those win over it",
            );
        }
    }

    let chosen: Vec<Value>;
    if use_record {
        chosen = from_record
            .iter()
            .map(|(d, m, name)| depot_value(*d, *m, &branch, name))
            .collect();
        let listed: Vec<String> = from_record
            .iter()
            .map(|(d, m, _)| format!("depot {d} manifest {m}"))
            .collect();
        note(
            quiet,
            &format!(
                "verifying the build recorded in Zakuinfo.txt at {dest}: {}",
                listed.join(", ")
            ),
        );
        if !want_public {
            note(
                quiet,
                "not asking steamcmd: the record names every depot and manifest, so it is what decides this check",
            );
        }
    } else {
        let Some(app_info) = info.as_ref() else {
            error("steamcmd returned no app info");
            return ExitCode::from(1);
        };
        dest = match appinfo_rs::port::destination(
            Value::String(root.clone()),
            appid,
            app_info.installdir.clone(),
            app_info.name.clone(),
        ) {
            Ok(Value::String(folder)) => join_path(&root, &folder),
            _ => join_path(&root, &format!("app_{appid}")),
        };
        let found = find_build_record(&folder, appid, &dest, &root);
        dest = found.0;
        let markers: Vec<Value> = app_info.depots.iter().map(|d| d.to_marker()).collect();
        let plan = match depotdownloader_rs::port::build_plan(
            appid,
            markers,
            PathBuf::from(&root),
            Some(branch.clone()),
            include_shared,
            include_language,
            Some(int_list(&depot_ids)),
            Some(int_list(&skip_depot)),
        ) {
            Ok(plan) => plan,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        chosen = plan
            .get("$tuple")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
    }

    if !Path::new(&dest).is_dir() {
        error(&format!("nothing downloaded at {dest}"));
        return ExitCode::from(1);
    }

    if info.is_none() && want_public {
        rule(quiet, "app info");
        match load_appinfo(appid, &steamcmd_exe, &steam_home, &creds, quiet) {
            Ok(value) => info = AppInfoView::from_value(&value),
            Err(message) => {
                warn(&format!(
                    "could not read app {appid} info ({message}); not comparing against the store"
                ));
            }
        }
    }
    if let Some(app_info) = info.as_ref() {
        let mut current: BTreeMap<i64, i64> = BTreeMap::new();
        for depot in &app_info.depots {
            if depot.manifest_id != 0 {
                current.insert(depot.depot_id, depot.manifest_id);
            }
        }
        let compared: Vec<(i64, i64)> = if use_record {
            from_record.iter().map(|(d, m, _)| (*d, *m)).collect()
        } else {
            chosen
                .iter()
                .filter_map(|marker| {
                    let attrs = marker_attrs(marker, "Depot")?;
                    Some((
                        as_i64(attrs.get("depot_id").unwrap_or(&Value::Null)),
                        as_i64(attrs.get("manifest_id").unwrap_or(&Value::Null)),
                    ))
                })
                .collect()
        };
        for (depot_id, manifest_id) in compared {
            if let Some(shipped) = current.get(&depot_id)
                && *shipped != manifest_id
            {
                note(
                    quiet,
                    &format!(
                        "depot {depot_id}: manifest {manifest_id} is on disk, but the store now ships {shipped}. Checking what is here, which is the point."
                    ),
                );
            }
        }
    }

    rule(quiet, "verifying");
    let native = match native_verify(&dest, &root, appid, &chosen, quiet) {
        Ok(result) => result,
        Err(message) => {
            error(&message);
            return ExitCode::from(1);
        }
    };
    let ok = match native {
        Some(ok) => ok,
        None => {
            match depotdownloader_rs::port::verify(
                PathBuf::from(&dest),
                appid,
                chosen.clone(),
                branch.clone(),
                None,
            ) {
                Ok(ok) => ok,
                Err(message) => {
                    error(&message);
                    return ExitCode::from(1);
                }
            }
        }
    };
    note(
        quiet,
        if ok {
            "verified"
        } else {
            "not verified -- see the note above"
        },
    );
    if want_json {
        let mut doc = Map::new();
        doc.insert("appid".to_string(), Value::from(appid));
        doc.insert("verified".to_string(), Value::Bool(ok));
        doc.insert("dest".to_string(), Value::String(dest));
        doc.insert("from_record".to_string(), Value::Bool(use_record));
        doc.insert("store_compared".to_string(), Value::Bool(info.is_some()));
        let mut text = String::new();
        py_json(&Value::Object(doc), 2, 0, &mut text);
        out_text(&text);
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
