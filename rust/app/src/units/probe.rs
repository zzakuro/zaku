//! Glue for `zaku probe`, `owned` and `harvest`: folder discovery, installed-app
//! listing and the harvest document are native.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use clap::ArgMatches;
use serde_json::{Map, Value, json};

use super::appinfo::{arg_error, help_for};
use super::common::{
    banner, error, expand_user, home_dir, join_path, norm_path, note, out_text, py_json, rule, warn,
};

fn arg_text(arg: &OsString) -> String {
    arg.to_string_lossy().to_string()
}

pub fn run(command: &str, matches: &ArgMatches) -> ExitCode {
    match command {
        "owned" => owned(matches),
        "harvest" => harvest(matches),
        _ => probe(matches),
    }
}

fn probe(matches: &ArgMatches) -> ExitCode {
    let mut folder = String::new();
    let mut want_json = false;
    let mut quiet = false;

    let mut iter = matches
        .get_many::<OsString>("args")
        .into_iter()
        .flatten()
        .peekable();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "--json" => want_json = true,
            "--quiet" => quiet = true,
            "-h" | "--help" => return help_for("probe"),
            "--max-running" => {
                let Some(value) = iter.next() else {
                    return arg_error("probe", "argument --max-running: expected one argument");
                };
                let raw = value.to_string_lossy();
                if raw.trim().parse::<i64>().is_err() {
                    return arg_error(
                        "probe",
                        &format!(
                            "argument --max-running: invalid int value: '{}'",
                            raw.trim()
                        ),
                    );
                }
            }
            other if other.starts_with("--max-running=") => {
                let raw = &other["--max-running=".len()..];
                if raw.trim().parse::<i64>().is_err() {
                    return arg_error(
                        "probe",
                        &format!(
                            "argument --max-running: invalid int value: '{}'",
                            raw.trim()
                        ),
                    );
                }
            }
            other if other.starts_with('-') => {
                return arg_error("probe", &format!("unrecognized arguments: {other}"));
            }
            other => {
                if !folder.is_empty() {
                    return arg_error("probe", &format!("unrecognized arguments: {other}"));
                }
                folder = other.to_string();
            }
        }
    }

    if folder.is_empty() {
        return arg_error("probe", "the following arguments are required: folder");
    }

    banner(quiet);
    rule(quiet, "probing");

    let found = match probe_rs::port::probe_folder(Value::String(folder.clone()), String::new()) {
        Ok(v) => v,
        Err(message) => {
            error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
            return ExitCode::from(1);
        }
    };

    let attrs = found
        .get("attrs")
        .cloned()
        .unwrap_or(Value::Object(Map::new()));
    let appid = attrs.get("appid").and_then(Value::as_i64).unwrap_or(0);
    let name = attrs
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let sources: Vec<String> = attrs
        .get("sources")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let candidates_raw = attrs
        .get("candidates")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut candidates: Vec<(i64, String)> = Vec::new();
    for c in &candidates_raw {
        if let Some(arr) = c.get("$tuple").and_then(Value::as_array) {
            let a = arr.first().and_then(Value::as_i64).unwrap_or(0);
            let s = arr.get(1).and_then(Value::as_str).unwrap_or("").to_string();
            candidates.push((a, s));
        }
    }
    let distinct: std::collections::BTreeSet<i64> = candidates.iter().map(|(a, _)| *a).collect();
    let confident = sources.len() > 1 || sources.first().map(String::as_str) == Some("marker");
    let contested = distinct.len() > 1;

    if appid == 0 {
        warn(&format!(
            "no app id could be proved from {folder}. Steam's own record is the only reliable source here -- point at the folder Steam installed into, or pass the id yourself."
        ));
        if !candidates.is_empty() {
            for (a, s) in &candidates {
                note(quiet, &format!("  {a}  from {s}"));
            }
        }
        if want_json {
            let doc = build_doc(&attrs, &sources, &candidates_raw, confident, contested);
            let mut text = String::new();
            py_json(&doc, 2, 0, &mut text);
            out_text(&text);
        }
        return ExitCode::from(1);
    }

    note(
        quiet,
        &format!(
            "{appid}  {}",
            if name.is_empty() {
                "(no name found)".to_string()
            } else {
                name.clone()
            }
        ),
    );
    note(quiet, &format!("  from   {}", sources.join(", ")));
    if contested {
        let rest: Vec<String> = candidates
            .iter()
            .skip(1)
            .map(|(a, s)| format!("{a} ({s})"))
            .collect();
        warn(&format!("  other candidates: {}", rest.join(", ")));
    }
    if !confident {
        warn("  only one source; pass the id explicitly if this is wrong");
    }
    if want_json {
        let doc = build_doc(&attrs, &sources, &candidates_raw, confident, contested);
        let mut text = String::new();
        py_json(&doc, 2, 0, &mut text);
        out_text(&text);
    }
    ExitCode::SUCCESS
}

fn build_doc(
    attrs: &Value,
    sources: &[String],
    candidates_raw: &[Value],
    confident: bool,
    contested: bool,
) -> Value {
    let appid = attrs.get("appid").cloned().unwrap_or(Value::Null);
    let name = attrs
        .get("name")
        .cloned()
        .unwrap_or(Value::String(String::new()));
    let folder = attrs
        .get("folder")
        .cloned()
        .unwrap_or(Value::String(String::new()));
    let steamapps = attrs
        .get("steamapps")
        .cloned()
        .unwrap_or(Value::String(String::new()));
    let cand_list: Vec<Value> = candidates_raw
        .iter()
        .map(|c| {
            if let Some(arr) = c.get("$tuple").and_then(Value::as_array) {
                let a = arr.first().cloned().unwrap_or(Value::Null);
                let s = arr.get(1).cloned().unwrap_or(Value::String(String::new()));
                json!({"appid": a, "source": s})
            } else {
                c.clone()
            }
        })
        .collect();
    json!({
        "appid": appid,
        "name": name,
        "folder": folder,
        "sources": sources,
        "candidates": cand_list,
        "confident": confident,
        "contested": contested,
        "steamapps": steamapps
    })
}

struct Common {
    library: String,
    out: String,
    allow: bool,
    quiet: bool,
    want_json: bool,
}

fn take_value<'a, I: Iterator<Item = &'a OsString>>(
    iter: &mut I,
    inline: Option<String>,
) -> Option<String> {
    if let Some(v) = inline {
        return Some(v);
    }
    iter.next().map(arg_text)
}

fn parse_common(matches: &ArgMatches, command: &str) -> Result<Common, ExitCode> {
    let mut c = Common {
        library: String::new(),
        out: home_dir()
            .map(|h| join_path(&h, "zakuro-depots"))
            .unwrap_or_else(|| "zakuro-depots".to_string()),
        allow: false,
        quiet: false,
        want_json: false,
    };
    let mut iter = matches.get_many::<OsString>("args").into_iter().flatten();
    while let Some(arg) = iter.next() {
        let text = arg_text(arg);
        if text == "-h" || text == "--help" {
            return Err(help_for(command));
        }
        if text.starts_with('-') {
            let name = text.split('=').next().unwrap_or("");
            let inline = text.split_once('=').map(|(_, v)| v.to_string());
            match name {
                "--quiet" => c.quiet = true,
                "--json" => c.want_json = true,
                "--allow-in-steam-library" => c.allow = true,
                "--library" => {
                    let Some(value) = take_value(&mut iter, inline.clone()) else {
                        return Err(arg_error(
                            command,
                            "argument --library: expected one argument",
                        ));
                    };
                    c.library = value;
                }
                "--out" => {
                    let Some(value) = take_value(&mut iter, inline.clone()) else {
                        return Err(arg_error(command, "argument --out: expected one argument"));
                    };
                    c.out = value;
                }
                "--max-running" => {
                    let Some(value) = take_value(&mut iter, inline.clone()) else {
                        return Err(arg_error(
                            command,
                            "argument --max-running: expected one argument",
                        ));
                    };
                    if value.trim().parse::<i64>().is_err() {
                        return Err(arg_error(
                            command,
                            &format!("argument --max-running: invalid int value: '{value}'"),
                        ));
                    }
                }
                _ => {
                    return Err(arg_error(
                        command,
                        &format!("unrecognized arguments: {text}"),
                    ));
                }
            }
            continue;
        }
        return Err(arg_error(
            command,
            &format!("unrecognized arguments: {text}"),
        ));
    }
    Ok(c)
}

fn library_root(c: &Common) -> Result<String, ExitCode> {
    if !c.library.is_empty() {
        return Ok(expand_user(&c.library));
    }
    let dest = norm_path(&expand_user(&c.out));
    if !c.allow
        && let Some((_, library)) =
            crate::web::state::guard_destination(Path::new(&dest), "download")
    {
        let lib = norm_path(&library.to_string_lossy());
        error(&format!(
            "{dest} is inside the Steam library at {lib}. This tool writes downloads, not installs, and putting one there makes Steam's view of the library and the disk disagree. Point --out somewhere else -- a plain empty directory is fine. If you know the existing library is not managed by Steam and you want the game beside it anyway, pass --allow-in-steam-library; nothing is written inside steamapps/ either way."
        ));
        return Err(ExitCode::from(1));
    }
    Ok(dest)
}

fn steamapps_path(root: &str) -> String {
    let path = Path::new(root);
    if path.file_name().and_then(|s| s.to_str()) == Some("steamapps") {
        norm_path(root)
    } else {
        norm_path(&format!("{root}/steamapps"))
    }
}

fn attrs_of(item: &Value) -> Option<&Map<String, Value>> {
    let map = item.as_object()?;
    if map.get("$object").and_then(Value::as_str) != Some("InstalledApp") {
        return None;
    }
    map.get("attrs")?.as_object()
}

fn int_of(v: Option<&Value>) -> i64 {
    v.and_then(Value::as_i64).unwrap_or(0)
}

fn str_of(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_string()
}

fn pairs_of(v: Option<&Value>) -> Vec<(i64, Value)> {
    let mut out = Vec::new();
    let Some(Value::Object(map)) = v else {
        return out;
    };
    let Some(Value::Array(rows)) = map.get("$dict") else {
        return out;
    };
    for row in rows {
        if let Some(arr) = row.as_array()
            && arr.len() >= 2
        {
            out.push((
                int_of(arr.first()),
                arr.get(1).cloned().unwrap_or(Value::Null),
            ));
        }
    }
    out.sort_by_key(|(k, _)| *k);
    out
}

fn installed_to_dict(attrs: &Map<String, Value>) -> Value {
    let appid = int_of(attrs.get("appid"));
    let state_flags = int_of(attrs.get("state_flags"));
    let fully = state_flags != 0 && (state_flags & 4) != 0 && (state_flags & 2048) == 0;
    let body_read = attrs
        .get("body_read")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut depots = Map::new();
    for (k, v) in pairs_of(attrs.get("depots")) {
        depots.insert(k.to_string(), v);
    }
    let mut details = Map::new();
    let mut base: Vec<i64> = Vec::new();
    let mut dlc: Vec<i64> = Vec::new();
    for (d, entry) in pairs_of(attrs.get("depot_details")) {
        let ea = entry
            .as_object()
            .and_then(|m| m.get("attrs"))
            .and_then(Value::as_object);
        let depot_id = int_of(ea.and_then(|a| a.get("depot_id")));
        let manifest_id = int_of(ea.and_then(|a| a.get("manifest_id")));
        let size = int_of(ea.and_then(|a| a.get("size")));
        let dlcappid = int_of(ea.and_then(|a| a.get("dlcappid")));
        if dlcappid > 0 {
            dlc.push(d);
        } else {
            base.push(d);
        }
        details.insert(
            d.to_string(),
            json!({
                "depot": depot_id,
                "manifest": manifest_id,
                "size": size,
                "dlcappid": dlcappid,
                "dlc": dlcappid > 0
            }),
        );
    }
    base.sort();
    dlc.sort();
    let mut shared = Map::new();
    for (k, v) in pairs_of(attrs.get("shared_depots")) {
        shared.insert(k.to_string(), v);
    }

    let mut doc = Map::new();
    doc.insert("appid".into(), json!(appid));
    doc.insert("name".into(), json!(str_of(attrs.get("name"))));
    doc.insert("installdir".into(), json!(str_of(attrs.get("installdir"))));
    doc.insert("state_flags".into(), json!(state_flags));
    doc.insert("buildid".into(), json!(int_of(attrs.get("buildid"))));
    doc.insert(
        "size_on_disk".into(),
        json!(int_of(attrs.get("size_on_disk"))),
    );
    doc.insert(
        "last_updated".into(),
        json!(int_of(attrs.get("last_updated"))),
    );
    doc.insert(
        "last_played".into(),
        json!(int_of(attrs.get("last_played"))),
    );
    doc.insert("depots".into(), Value::Object(depots));
    doc.insert("depot_details".into(), Value::Object(details));
    doc.insert("base_depots".into(), json!(base));
    doc.insert("dlc_depots".into(), json!(dlc));
    doc.insert("shared_depots".into(), Value::Object(shared));
    doc.insert("source".into(), json!(str_of(attrs.get("source"))));
    doc.insert("fully_installed".into(), Value::Bool(fully));
    doc.insert("body_read".into(), Value::Bool(body_read));
    Value::Object(doc)
}

fn owned(matches: &ArgMatches) -> ExitCode {
    let c = match parse_common(matches, "owned") {
        Ok(c) => c,
        Err(code) => return code,
    };
    banner(c.quiet);
    rule(c.quiet, "reading library");
    let root = match library_root(&c) {
        Ok(root) => root,
        Err(code) => return code,
    };
    let steamapps = steamapps_path(&root);
    if !Path::new(&steamapps).is_dir() {
        error(&format!(
            "no steamapps folder at {steamapps}. Point --library at a Steam library root, or at its steamapps folder."
        ));
        return ExitCode::from(1);
    }
    let installed = match probe_rs::port::read_installed(std::path::PathBuf::from(&steamapps)) {
        Ok(v) => v,
        Err(message) => {
            error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
            return ExitCode::from(1);
        }
    };
    if installed.is_empty() {
        warn(&format!("{steamapps} holds no readable app manifests"));
        if c.want_json {
            out_text("[]");
        }
        return ExitCode::from(1);
    }

    let mut total: i64 = 0;
    let mut dicts: Vec<Value> = Vec::new();
    let mut incomplete: Vec<i64> = Vec::new();
    for item in &installed {
        let Some(attrs) = attrs_of(item) else {
            error("a manifest could not be read");
            return ExitCode::from(1);
        };
        let appid = int_of(attrs.get("appid"));
        let name = str_of(attrs.get("name"));
        let installdir = str_of(attrs.get("installdir"));
        let body_read = attrs
            .get("body_read")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let size = int_of(attrs.get("size_on_disk"));
        total += size;
        let state_flags = int_of(attrs.get("state_flags"));
        let fully = state_flags != 0 && (state_flags & 4) != 0 && (state_flags & 2048) == 0;
        if !fully {
            incomplete.push(appid);
        }
        let mut flag = if fully { "" } else { "  (incomplete)" }.to_string();
        if !body_read {
            flag = "  (name and depots unreadable)".to_string();
        }
        let label = if !name.is_empty() {
            name
        } else if !installdir.is_empty() {
            installdir
        } else {
            "(no name in the manifest)".to_string()
        };
        note(c.quiet, &format!("{appid:>9}  {label}{flag}"));
        dicts.push(installed_to_dict(attrs));
    }
    note(c.quiet, "");
    let human = batch_rs::port::human(total).unwrap_or_else(|_| total.to_string());
    note(
        c.quiet,
        &format!("{} app(s), {human} on disk", installed.len()),
    );
    let blank = match probe_rs::port::unreadable(installed.clone()) {
        Ok(v) => v,
        Err(message) => {
            error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
            return ExitCode::from(1);
        }
    };
    if !blank.is_empty() {
        let ids: Vec<String> = blank.iter().map(|a| a.to_string()).collect();
        warn(&format!(
            "{} manifest(s) had a readable app id but an unreadable body ({}). Names, sizes and depot manifests for those are unknown, not zero.",
            blank.len(),
            ids.join(", ")
        ));
    }
    if c.want_json {
        let mut doc = Map::new();
        doc.insert("library".into(), json!(steamapps));
        doc.insert("apps".into(), json!(installed.len()));
        doc.insert("bytes".into(), json!(total));
        doc.insert("incomplete".into(), json!(incomplete));
        doc.insert("unreadable_bodies".into(), json!(blank));
        doc.insert("installed".into(), Value::Array(dicts));
        let mut text = String::new();
        py_json(&Value::Object(doc), 2, 0, &mut text);
        out_text(&text);
    }
    ExitCode::SUCCESS
}

fn value_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(text)) => text.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

fn plan_describe(attrs: &Map<String, Value>) -> String {
    let appid = value_i64(attrs.get("appid"));
    let mut bits = vec![format!(
        "app {}",
        if appid == 0 {
            "(none)".to_string()
        } else {
            appid.to_string()
        }
    )];
    let keys = attrs.get("keys").and_then(Value::as_object);
    if let Some(depots) = attrs.get("depots").and_then(Value::as_object) {
        let mut ids: Vec<i64> = depots
            .keys()
            .filter_map(|k| k.parse::<i64>().ok())
            .collect();
        ids.sort_unstable();
        for d in ids {
            let manifest = depots
                .get(&d.to_string())
                .map(|v| value_i64(Some(v)))
                .unwrap_or(0);
            let mark = if keys.is_some_and(|k| k.contains_key(&d.to_string())) {
                " (encrypted, key present)"
            } else {
                ""
            };
            bits.push(format!("depot {d} manifest {manifest}{mark}"));
        }
    }
    let mut unpinned: Vec<i64> = attrs
        .get("unpinned")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(|v| value_i64(Some(v))).collect())
        .unwrap_or_default();
    unpinned.sort_unstable();
    if !unpinned.is_empty() {
        bits.push(format!(
            "unpinned: {}",
            unpinned
                .iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(tokens) = attrs.get("tokens").and_then(Value::as_object)
        && !tokens.is_empty()
    {
        let mut ids: Vec<i64> = tokens
            .keys()
            .filter_map(|k| k.parse::<i64>().ok())
            .collect();
        ids.sort_unstable();
        bits.push(format!(
            "token for app {}",
            ids.iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    bits.join("; ")
}

fn plan_key_lines(attrs: &Map<String, Value>) -> Vec<String> {
    let Some(keys) = attrs.get("keys").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut ids: Vec<i64> = keys.keys().filter_map(|k| k.parse::<i64>().ok()).collect();
    ids.sort_unstable();
    let mut out = Vec::new();
    for d in ids {
        let Some(entry) = keys.get(&d.to_string()) else {
            continue;
        };
        let key = entry
            .get("attrs")
            .and_then(|a| a.get("key"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !key.is_empty() {
            out.push(format!("{d};{key}"));
        }
    }
    out
}

fn plan_encrypted(attrs: &Map<String, Value>) -> Vec<i64> {
    let Some(keys) = attrs.get("keys").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut ids: Vec<i64> = keys
        .iter()
        .filter(|(_, entry)| {
            entry
                .get("attrs")
                .and_then(|a| a.get("encrypted"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .filter_map(|(k, _)| k.parse::<i64>().ok())
        .collect();
    ids.sort_unstable();
    ids
}

fn cached_rows(cached: &Value) -> Vec<(i64, Vec<String>)> {
    let mut out = Vec::new();
    let Some(rows) = cached.get("$dict").and_then(Value::as_array) else {
        return out;
    };
    for row in rows {
        let Some(pair) = row.as_array() else { continue };
        let depot = value_i64(pair.first());
        let mut names = Vec::new();
        if let Some(items) = pair.get(1).and_then(Value::as_array) {
            for item in items {
                let path = match item {
                    Value::String(text) => text.clone(),
                    Value::Object(map) => map
                        .get("$path")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    _ => String::new(),
                };
                if let Some(name) = Path::new(&path).file_name() {
                    names.push(name.to_string_lossy().to_string());
                }
            }
        }
        out.push((depot, names));
    }
    out.sort_by_key(|(depot, _)| *depot);
    out
}

fn harvest(matches: &ArgMatches) -> ExitCode {
    let c = match parse_common(matches, "harvest") {
        Ok(c) => c,
        Err(code) => return code,
    };
    banner(c.quiet);
    rule(c.quiet, "reading library");
    let root = match library_root(&c) {
        Ok(root) => root,
        Err(code) => return code,
    };
    let steamapps = steamapps_path(&root);
    let installed = match probe_rs::port::read_installed(std::path::PathBuf::from(&steamapps)) {
        Ok(v) => v,
        Err(message) => {
            error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
            return ExitCode::from(1);
        }
    };
    if installed.is_empty() {
        error(&format!("no readable app manifests under {steamapps}"));
        return ExitCode::from(1);
    }

    let home_path = match probe_rs::port::steam_root(std::path::PathBuf::from(&steamapps)) {
        Ok(path) => path,
        Err(message) => {
            error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
            return ExitCode::from(1);
        }
    };
    let home = norm_path(&home_path.to_string_lossy());
    let cached_value = match probe_rs::port::cached_manifest_paths(home_path) {
        Ok(value) => value,
        Err(message) => {
            error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
            return ExitCode::from(1);
        }
    };
    let cached = cached_rows(&cached_value);

    let mut pinned: Vec<(i64, String)> = Vec::new();
    for item in &installed {
        let Some(attrs) = attrs_of(item) else {
            error("a manifest could not be read");
            return ExitCode::from(1);
        };
        let appid = int_of(attrs.get("appid"));
        let lua = match probe_rs::port::find_stplugin(std::path::PathBuf::from(&home), appid) {
            Ok(Some(path)) => path,
            Ok(None) => continue,
            Err(message) => {
                error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
                return ExitCode::from(1);
            }
        };
        let lua_text = norm_path(&lua.to_string_lossy());
        match luatools_rs::port::read_lua(Value::String(lua_text.clone()), 0) {
            Ok(_) => pinned.push((appid, lua_text)),
            Err(err) => {
                if err.starts_with("OSError") {
                    continue;
                }
                error(err.strip_prefix("SystemExit: ").unwrap_or(&err));
                return ExitCode::from(1);
            }
        }
    }

    if !cached.is_empty() {
        let count: usize = cached.iter().map(|(_, names)| names.len()).sum();
        note(
            c.quiet,
            &format!(
                "{count} cached manifest(s) in {} across {} depot(s)",
                join_path(&home, "depotcache"),
                cached.len()
            ),
        );
    }
    if !pinned.is_empty() {
        note(
            c.quiet,
            &format!(
                "{} pinning lua(s) in {}",
                pinned.len(),
                join_path(&join_path(&home, "config"), "stplug-in")
            ),
        );
    }
    note(c.quiet, "");

    let mut rows: Vec<Value> = Vec::new();
    for app in &installed {
        let Some(attrs) = attrs_of(app) else {
            error("a manifest could not be read");
            return ExitCode::from(1);
        };
        let appid = int_of(attrs.get("appid"));
        let name = str_of(attrs.get("name"));
        let installdir = str_of(attrs.get("installdir"));
        let buildid = int_of(attrs.get("buildid"));
        let size_on_disk = int_of(attrs.get("size_on_disk"));
        let state_flags = int_of(attrs.get("state_flags"));
        let fully = state_flags != 0 && (state_flags & 4) != 0 && (state_flags & 2048) == 0;
        let body_read = attrs
            .get("body_read")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let mut installed_manifests = Map::new();
        let mut depot_count = 0usize;
        for (depot, value) in pairs_of(attrs.get("depots")) {
            installed_manifests.insert(depot.to_string(), json!(value_i64(Some(&value))));
            depot_count += 1;
        }
        let mut depot_details = Map::new();
        let mut base: Vec<i64> = Vec::new();
        let mut dlc: Vec<i64> = Vec::new();
        for (depot, entry) in pairs_of(attrs.get("depot_details")) {
            let ea = entry
                .as_object()
                .and_then(|m| m.get("attrs"))
                .and_then(Value::as_object);
            let depot_id = ea.map_or(0, |a| int_of(a.get("depot_id")));
            let manifest_id = ea.map_or(0, |a| int_of(a.get("manifest_id")));
            let size = ea.map_or(0, |a| int_of(a.get("size")));
            let dlcappid = ea.map_or(0, |a| int_of(a.get("dlcappid")));
            let is_dlc = dlcappid > 0;
            if is_dlc {
                dlc.push(depot);
            } else {
                base.push(depot);
            }
            depot_details.insert(
                depot.to_string(),
                json!({
                    "depot": depot_id,
                    "manifest": manifest_id,
                    "size": size,
                    "dlcappid": dlcappid,
                    "dlc": is_dlc
                }),
            );
        }
        base.sort_unstable();
        dlc.sort_unstable();
        let mut shared = Map::new();
        for (depot, value) in pairs_of(attrs.get("shared_depots")) {
            shared.insert(depot.to_string(), json!(value_i64(Some(&value))));
        }

        let lua_path = pinned
            .iter()
            .find(|(a, _)| *a == appid)
            .map(|(_, path)| path.clone());
        let mut plan_depots = Map::new();
        if let Some(path) = &lua_path {
            match luatools_rs::port::read_lua(Value::String(path.clone()), 0) {
                Ok(parsed) => {
                    if let Some(plan) = parsed.get("attrs").and_then(Value::as_object) {
                        let depots = plan.get("depots").and_then(Value::as_object);
                        if let Some(map) = depots
                            && !map.is_empty()
                        {
                            let mut ids: Vec<i64> =
                                map.keys().filter_map(|k| k.parse::<i64>().ok()).collect();
                            ids.sort_unstable();
                            for d in ids {
                                if let Some(m) = map.get(&d.to_string()) {
                                    plan_depots.insert(d.to_string(), json!(value_i64(Some(m))));
                                }
                            }
                            for line in plan_describe(plan).split("; ") {
                                note(c.quiet, &format!("            {line}"));
                            }
                            let keys_lines = plan_key_lines(plan);
                            if !keys_lines.is_empty() {
                                note(
                                    c.quiet,
                                    &format!(
                                        "            {} depot key(s) available",
                                        keys_lines.len()
                                    ),
                                );
                            }
                            let encrypted = plan_encrypted(plan);
                            if !encrypted.is_empty() {
                                note(
                                    c.quiet,
                                    &format!(
                                        "            encrypted depots: {}",
                                        encrypted
                                            .iter()
                                            .map(|d| d.to_string())
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    ),
                                );
                            }
                        }
                    }
                }
                Err(err) => {
                    if !err.starts_with("OSError") {
                        error(err.strip_prefix("SystemExit: ").unwrap_or(&err));
                        return ExitCode::from(1);
                    }
                }
            }
        }

        let mut row = Map::new();
        row.insert("appid".into(), json!(appid));
        row.insert("name".into(), Value::String(name.clone()));
        row.insert("installdir".into(), Value::String(installdir));
        row.insert("buildid".into(), json!(buildid));
        row.insert("size_on_disk".into(), json!(size_on_disk));
        row.insert("fully_installed".into(), Value::Bool(fully));
        row.insert("body_read".into(), Value::Bool(body_read));
        row.insert(
            "installed_manifests".into(),
            Value::Object(installed_manifests),
        );
        row.insert("depot_details".into(), Value::Object(depot_details));
        row.insert("base_depots".into(), json!(base));
        row.insert("dlc_depots".into(), json!(dlc));
        row.insert("shared_depots".into(), Value::Object(shared));
        row.insert(
            "stplug_in".into(),
            match lua_path {
                Some(path) => Value::String(path),
                None => Value::Null,
            },
        );
        row.insert("pinned_manifests".into(), Value::Object(plan_depots));
        rows.push(Value::Object(row));

        let label = if body_read {
            name
        } else {
            "(body unreadable)".to_string()
        };
        let extra = if !dlc.is_empty() {
            format!("  [{} base + {} dlc depots]", base.len(), dlc.len())
        } else {
            String::new()
        };
        note(
            c.quiet,
            &format!("{appid:>9}  {label}  ({depot_count} depots, build {buildid}){extra}"),
        );
    }
    let blank = match probe_rs::port::unreadable(installed.clone()) {
        Ok(v) => v,
        Err(message) => {
            error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
            return ExitCode::from(1);
        }
    };
    if !blank.is_empty() {
        warn(&format!(
            "{} manifest(s) had a readable id but an unreadable body; their `installed_manifests` are empty because they are unknown, not because the app has no depots.",
            blank.len()
        ));
    }
    if c.want_json {
        let mut cached_map = Map::new();
        for (depot, names) in &cached {
            cached_map.insert(
                depot.to_string(),
                Value::Array(names.iter().cloned().map(Value::String).collect()),
            );
        }
        let mut doc = Map::new();
        doc.insert("library".into(), json!(steamapps));
        doc.insert("steam_root".into(), json!(home));
        doc.insert("cached_manifests".into(), Value::Object(cached_map));
        doc.insert("apps".into(), Value::Array(rows));
        doc.insert("unreadable_bodies".into(), json!(blank));
        let mut text = String::new();
        py_json(&Value::Object(doc), 2, 0, &mut text);
        out_text(&text);
    }
    ExitCode::SUCCESS
}
