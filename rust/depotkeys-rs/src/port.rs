//! The Rust port of `depotkeys.py`.
//!
//! The Python-side glue in `lib.rs` does the pathlib normalisation, the file
//! read and the VDF parse (bridge-kept neighbours: `pathlib` normalisation
//! and the `vdf` module this unit imports) and hands this module a prepared
//! outcome:
//!
//! - `{"read_error": str}` -- `Path.read_bytes()` raised that `OSError` text.
//! - `{"parse_error": str}` -- `vdf.loads`/`loads_binary` raised that
//!   `VdfError` text.
//! - `{"encoding": "text"|"binary", "tree": <parsed tree>}` -- parsed fine.
//!
//! `display` is `str(Path(path).expanduser())`, computed by the glue, because
//! every note this module returns embeds it. Everything below is the unit's
//! own logic: the depot-table walk, the key/depot-id matching, the note
//! selection, and `resolve`'s lua-first merge with Python's dict-update and
//! truthiness semantics for the arguments it is fed.

#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};

const NO_CONFIG_VDF_ERROR: &str = "no config.vdf was consulted, because this tool does not go \
     looking for one. Keys come from the lua package, or from the \
     key database. If you want your own Steam's keys, pass \
     --config-vdf <path> or set ZC_STEAM_CONFIG_VDF.";

fn type_name(value: &Value) -> String {
    match value {
        Value::Null => "NoneType".to_string(),
        Value::Bool(_) => "bool".to_string(),
        Value::Number(n) => {
            if n.is_f64() {
                "float".to_string()
            } else {
                "int".to_string()
            }
        }
        Value::String(_) => "str".to_string(),
        Value::Array(_) => "list".to_string(),
        Value::Object(o) => {
            if o.len() == 2
                && let Some(Value::String(class)) = o.get("$object")
            {
                return class.clone();
            }
            if o.len() == 1 {
                return match o.keys().next().map(String::as_str) {
                    Some("$tuple") => "tuple".to_string(),
                    Some("$bytes") => "bytes".to_string(),
                    Some("$set") => "set".to_string(),
                    Some("$path") => "WindowsPath".to_string(),
                    Some("$int") => "int".to_string(),
                    Some("$float") | Some("$num") => "float".to_string(),
                    Some("$datetime") => "datetime".to_string(),
                    Some("$date") => "date".to_string(),
                    Some("$decimal") => "Decimal".to_string(),
                    Some("$complex") => "complex".to_string(),
                    Some("$utf16") | Some("$codepoints") => "str".to_string(),
                    _ => "dict".to_string(),
                };
            }
            "dict".to_string()
        }
    }
}

fn not_iterable(value: &Value) -> String {
    format!("TypeError: '{}' object is not iterable", type_name(value))
}

fn unhashable(value: &Value) -> String {
    format!("TypeError: unhashable type: '{}'", type_name(value))
}

/// Python truthiness of an encoded argument value (`lua_keys or {}`, etc.).
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i != 0
            } else if let Some(u) = n.as_u64() {
                u != 0
            } else {
                n.as_f64().is_some_and(|f| f != 0.0)
            }
        }
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => {
            if o.len() == 2 && o.contains_key("$object") && o.contains_key("attrs") {
                return true;
            }
            if o.len() == 1 {
                match o.values().next() {
                    Some(Value::Array(a)) => return !a.is_empty(),
                    Some(Value::Object(inner)) => return !inner.is_empty(),
                    Some(Value::String(s)) => {
                        return match o.keys().next().map(String::as_str) {
                            Some("$int") => canonical_int(s) != "0",
                            Some("$num") => s != "0" && s != "-0",
                            _ => !s.is_empty(),
                        };
                    }
                    Some(Value::Bool(b)) => return *b,
                    _ => return true,
                }
            }
            !o.is_empty()
        }
    }
}

fn canonical_int(text: &str) -> String {
    let text = text.strip_prefix('+').unwrap_or(text);
    if let Ok(v) = text.parse::<i128>() {
        return v.to_string();
    }
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        "0".to_string()
    } else if negative {
        format!("-{digits}")
    } else {
        digits.to_string()
    }
}

/// A hash-equality key for a value usable as a dict key, or `None` when
/// Python would call it unhashable. Numbers compare across int/float/bool
/// the way Python dicts do (`1`, `True` and `1.0` are one key).
fn hash_key(value: &Value) -> Option<String> {
    match value {
        Value::Null => Some("N".to_string()),
        Value::Bool(true) => Some("n:1".to_string()),
        Value::Bool(false) => Some("n:0".to_string()),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(format!("n:{i}"))
            } else if let Some(u) = n.as_u64() {
                Some(format!("n:{u}"))
            } else {
                let f = n.as_f64()?;
                number_hash(f)
            }
        }
        Value::String(s) => Some(format!("s:{s}")),
        Value::Array(_) => None,
        Value::Object(o) => {
            if o.len() == 2 && o.contains_key("$object") && o.contains_key("attrs") {
                return Some(format!(
                    "o:{}",
                    serde_json::to_string(value).unwrap_or_default()
                ));
            }
            if o.len() == 1 {
                let (marker, inner) = o.iter().next()?;
                return match marker.as_str() {
                    "$int" => inner.as_str().map(|s| format!("n:{}", canonical_int(s))),
                    "$num" => match inner.as_str() {
                        Some("-0") => Some("n:0".to_string()),
                        Some(other) => Some(format!("f:{other}")),
                        None => None,
                    },
                    "$float" => Some(format!(
                        "f:{}",
                        serde_json::to_string(inner).unwrap_or_default()
                    )),
                    "$path" => match inner {
                        Value::String(s) => Some(format!("p:{s}")),
                        _ => Some(format!(
                            "p:{}",
                            serde_json::to_string(inner).unwrap_or_default()
                        )),
                    },
                    "$bytes" => inner.as_array().map(|bytes| {
                        format!(
                            "b:{}",
                            bytes
                                .iter()
                                .map(|b| b.to_string())
                                .collect::<Vec<_>>()
                                .join(",")
                        )
                    }),
                    "$tuple" => match inner.as_array() {
                        Some(items) => {
                            let mut parts = Vec::with_capacity(items.len());
                            for item in items {
                                parts.push(hash_key(item)?);
                            }
                            Some(format!("t:[{}]", parts.join(",")))
                        }
                        None => None,
                    },
                    "$utf16" | "$codepoints" | "$datetime" | "$date" | "$time" | "$timedelta"
                    | "$decimal" | "$fraction" | "$complex" | "$uuid" => Some(format!(
                        "m:{}",
                        serde_json::to_string(value).unwrap_or_default()
                    )),
                    _ => None,
                };
            }
            None
        }
    }
}

fn number_hash(f: f64) -> Option<String> {
    if f == 0.0 {
        return Some("n:0".to_string());
    }
    if f.is_nan() {
        return Some("f:nan".to_string());
    }
    if f.is_infinite() {
        return Some(if f > 0.0 {
            "f:inf".into()
        } else {
            "f:-inf".into()
        });
    }
    if f.fract() == 0.0 && f.abs() < 1.0e38 {
        return Some(format!("n:{}", f as i128));
    }
    Some(format!("f:{f:?}"))
}

/// The `(key, value)` entries of a value that encodes a dict: a plain
/// string-keyed object, a `{"$object": {...}}`-wrapped one (the shape the
/// converter gives a marker-shaped dict), or `{"$dict": [[k, v], ...]}`.
fn dict_entries(value: &Value) -> Option<Vec<(Value, Value)>> {
    let Value::Object(o) = value else {
        return None;
    };
    if o.len() == 1 {
        if let Some(Value::Array(pairs)) = o.get("$dict") {
            let mut entries = Vec::with_capacity(pairs.len());
            for pair in pairs {
                let pair = pair.as_array()?;
                if pair.len() != 2 {
                    return None;
                }
                entries.push((pair[0].clone(), pair[1].clone()));
            }
            return Some(entries);
        }
        if let Some(Value::Object(inner)) = o.get("$object") {
            return Some(
                inner
                    .iter()
                    .map(|(k, v)| (Value::String(k.clone()), v.clone()))
                    .collect(),
            );
        }
    }
    if o.len() == 2 && o.contains_key("$object") && o.contains_key("attrs") {
        return None;
    }
    Some(
        o.iter()
            .map(|(k, v)| (Value::String(k.clone()), v.clone()))
            .collect(),
    )
}

/// The items Python iteration yields for a value, for the sequence-shaped
/// encodings. Dicts iterate their keys.
fn sequence_items(value: &Value) -> Result<Vec<Value>, String> {
    match value {
        Value::Array(items) => Ok(items.clone()),
        Value::String(text) => Ok(text.chars().map(|c| Value::String(c.to_string())).collect()),
        Value::Object(o) => {
            if o.len() == 1 {
                let Some((marker, inner)) = o.iter().next() else {
                    return Err(not_iterable(value));
                };
                match marker.as_str() {
                    "$tuple" | "$set" => {
                        return inner.as_array().cloned().ok_or_else(|| not_iterable(value));
                    }
                    "$bytes" => {
                        return inner.as_array().cloned().ok_or_else(|| not_iterable(value));
                    }
                    "$utf16" => {
                        if let Some(units) = inner.as_array() {
                            let codes: Vec<u16> = units
                                .iter()
                                .filter_map(Value::as_u64)
                                .filter_map(|u| u16::try_from(u).ok())
                                .collect();
                            return Ok(String::from_utf16_lossy(&codes)
                                .chars()
                                .map(|c| Value::String(c.to_string()))
                                .collect());
                        }
                        return Err(not_iterable(value));
                    }
                    "$codepoints" => {
                        if let Some(points) = inner.as_array() {
                            return Ok(points
                                .iter()
                                .filter_map(Value::as_u64)
                                .filter_map(|u| u32::try_from(u).ok().and_then(char::from_u32))
                                .map(|c| Value::String(c.to_string()))
                                .collect());
                        }
                        return Err(not_iterable(value));
                    }
                    _ => {}
                }
            }
            match dict_entries(value) {
                Some(entries) => Ok(entries.into_iter().map(|(k, _)| k).collect()),
                None => Err(not_iterable(value)),
            }
        }
        _ => Err(not_iterable(value)),
    }
}

fn unpack_pair(element: &Value, index: usize) -> Result<(Value, Value), String> {
    let items = sequence_items(element)?;
    match items.as_slice() {
        [key, value] => Ok((key.clone(), value.clone())),
        _ => Err(format!(
            "ValueError: dictionary update sequence element #{index} has length {}; \
             2 is required",
            items.len()
        )),
    }
}

/// A Python dict being built: insertion-ordered, first key object kept when
/// an equal key overwrites, like the real thing.
struct DictBuilder {
    entries: Vec<(Value, Value)>,
    hashes: Vec<String>,
}

impl DictBuilder {
    fn new() -> Self {
        DictBuilder {
            entries: Vec::new(),
            hashes: Vec::new(),
        }
    }

    fn set(&mut self, key: Value, value: Value) -> Result<(), String> {
        let hash = hash_key(&key).ok_or_else(|| unhashable(&key))?;
        if let Some(pos) = self.hashes.iter().position(|h| *h == hash) {
            self.entries[pos].1 = value;
        } else {
            self.hashes.push(hash);
            self.entries.push((key, value));
        }
        Ok(())
    }

    fn contains(&self, key: &Value) -> Result<bool, String> {
        let hash = hash_key(key).ok_or_else(|| unhashable(key))?;
        Ok(self.hashes.contains(&hash))
    }

    fn contains_hash(&self, hash: &str) -> bool {
        self.hashes.iter().any(|h| h == hash)
    }

    /// `{"$dict": [[k, v], ...]}` -- the encoding that survives conversion
    /// back into a Python dict with its key types intact.
    fn encoded(&self) -> Value {
        Value::Object(Map::from_iter([(
            "$dict".to_string(),
            Value::Array(
                self.entries
                    .iter()
                    .map(|(k, v)| Value::Array(vec![k.clone(), v.clone()]))
                    .collect(),
            ),
        )]))
    }
}

fn dict_update(builder: &mut DictBuilder, source: &Value) -> Result<(), String> {
    if let Some(entries) = dict_entries(source) {
        for (key, value) in entries {
            builder.set(key, value)?;
        }
        return Ok(());
    }
    for (index, element) in sequence_items(source)?.iter().enumerate() {
        let (key, value) = unpack_pair(element, index)?;
        builder.set(key, value)?;
    }
    Ok(())
}

fn py_whitespace(ch: char) -> bool {
    ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch)
}

fn py_strip(text: &str) -> &str {
    text.trim_matches(py_whitespace)
}

fn py_lower(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// A parsed tree node as a dict, unwrapping the `{"$object": {...}}` shape a
/// marker-shaped genuine dict arrives in.
fn tree_dict(value: &Value) -> Option<&Map<String, Value>> {
    let Value::Object(o) = value else {
        return None;
    };
    if o.len() == 1
        && let Some(Value::Object(inner)) = o.get("$object")
    {
        return Some(inner);
    }
    if o.len() == 2 && o.contains_key("$object") && o.contains_key("attrs") {
        return None;
    }
    Some(o)
}

fn walk(node: &Map<String, Value>, depth: usize, out: &mut Vec<(String, Value)>) {
    if depth > 512 {
        return;
    }
    for (name, value) in node {
        out.push((name.clone(), value.clone()));
        if let Some(child) = tree_dict(value) {
            walk(child, depth + 1, out);
        }
    }
}

/// `^\d{1,10}$` as the depot-id pattern reads it, `$` before a trailing
/// newline included. Digits are ASCII here; a non-ASCII decimal digit in a
/// depot id is a misparse this port does not chase.
fn depot_id(text: &str) -> Option<i64> {
    let body = text.strip_suffix('\n').unwrap_or(text);
    if body.is_empty() || body.len() > 10 || !body.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    body.parse::<i64>().ok()
}

/// `^[0-9a-fA-F]{64}$`, trailing-newline allowance included.
fn key_matches(text: &str) -> bool {
    let body = text.strip_suffix('\n').unwrap_or(text);
    body.len() == 64 && body.bytes().all(|b| b.is_ascii_hexdigit())
}

fn from_outcome(display: &str, outcome: &Value) -> (Vec<(i64, String)>, String) {
    if let Some(Value::String(detail)) = outcome.get("read_error") {
        return (Vec::new(), format!("cannot read {display}: {detail}"));
    }
    let (encoding, tree_owned): (String, Option<Value>) =
        if let Some(Value::String(detail)) = outcome.get("parse_error") {
            return (
                Vec::new(),
                format!("{display} is not readable KeyValues: {detail}"),
            );
        } else {
            (
                outcome
                    .get("encoding")
                    .and_then(Value::as_str)
                    .unwrap_or("text")
                    .to_string(),
                outcome.get("tree").cloned(),
            )
        };
    let mut keys: Vec<(i64, String)> = Vec::new();
    let mut tables = 0usize;
    if let Some(tree) = tree_owned.as_ref().and_then(tree_dict) {
        let mut flat: Vec<(String, Value)> = Vec::new();
        walk(tree, 0, &mut flat);
        for (name, value) in &flat {
            if py_lower(py_strip(name)) != "depots" {
                continue;
            }
            let Some(table) = tree_dict(value) else {
                continue;
            };
            tables += 1;
            for (depot_text, entry) in table {
                let Some(depot) = depot_id(depot_text) else {
                    continue;
                };
                let Some(entry) = tree_dict(entry) else {
                    continue;
                };
                let Some(Value::String(key)) = entry.get("DecryptionKey") else {
                    continue;
                };
                if !key_matches(key) {
                    continue;
                }
                if !keys.iter().any(|(d, _)| *d == depot) {
                    keys.push((depot, key.clone()));
                }
            }
        }
    }
    let note = if keys.is_empty() {
        if tables > 0 {
            format!("{display} ({encoding}) has a depot table but no usable DecryptionKey in it")
        } else {
            format!("{display} ({encoding}) held no depot keys")
        }
    } else {
        format!("{display} ({encoding})")
    };
    (keys, note)
}

/// Port of `from_config_vdf` (`depotkeys.py:161`), over a prepared outcome:
/// returns `[keys, note]` with the keys `$dict`-encoded.
pub fn from_config_vdf(display: String, outcome: Value) -> Result<Value, String> {
    let (keys, note) = from_outcome(&display, &outcome);
    let pairs: Vec<Value> = keys
        .into_iter()
        .map(|(depot, key)| json!([depot, key]))
        .collect();
    Ok(json!([{"$dict": pairs}, note]))
}

fn home_dir() -> Option<std::path::PathBuf> {
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.is_empty()
    {
        return Some(std::path::PathBuf::from(profile));
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return Some(std::path::PathBuf::from(home));
    }
    let drive = std::env::var("HOMEDRIVE").ok()?;
    let path = std::env::var("HOMEPATH").ok()?;
    if drive.is_empty() && path.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(format!("{drive}{path}")))
    }
}

fn expanduser_path(text: &str) -> std::path::PathBuf {
    if (text == "~" || text.starts_with("~/") || text.starts_with("~\\"))
        && let Some(home) = home_dir()
    {
        if text == "~" {
            return home;
        }
        return home.join(&text[2..]);
    }
    std::path::PathBuf::from(text)
}

/// Port of `find_config_vdf` (`depotkeys.py:139`): a `config.vdf` to read, or
/// `None`. The hint wins over `ZC_STEAM_CONFIG_VDF`; there are no fallback
/// places to guess (`_CONFIG_VDF_PLACES` is empty).
pub fn find_config_vdf(hint: &str) -> Option<std::path::PathBuf> {
    if !hint.is_empty() {
        let path = expanduser_path(hint);
        return path.is_file().then_some(path);
    }
    let env = std::env::var("ZC_STEAM_CONFIG_VDF").unwrap_or_default();
    let env = env.trim();
    if !env.is_empty() {
        let path = expanduser_path(env);
        return path.is_file().then_some(path);
    }
    None
}

/// Port of `resolve` (`depotkeys.py:225`). `found` is the glue's answer to
/// `find_config_vdf` plus the prepared `from_config_vdf` outcome for it:
/// `{"present": false}` or `{"present": true, "display": ..., "outcome": ...}`.
/// The returned attrs carry a `"$log_note"` the glue passes to `log.note`.
pub fn resolve(
    lua_keys: Option<Value>,
    wanted: Option<Value>,
    config_vdf: String,
    use_config_vdf: bool,
    found: Value,
) -> Result<Value, String> {
    let mut keys = DictBuilder::new();
    if let Some(lua) = &lua_keys
        && is_truthy(lua)
    {
        dict_update(&mut keys, lua)?;
    }
    let mut origins = DictBuilder::new();
    for (key, _) in &keys.entries {
        origins.set(key.clone(), json!("lua"))?;
    }

    let mut config_field = String::new();
    let mut config_error = String::new();
    let mut log_note: Value = Value::Null;

    if use_config_vdf {
        let present = found.get("present") == Some(&Value::Bool(true));
        if !present {
            if !config_vdf.is_empty() {
                config_error =
                    format!("no config.vdf at {config_vdf}; pass a path Steam actually has");
            } else {
                config_error = NO_CONFIG_VDF_ERROR.to_string();
            }
        } else {
            let display = found
                .get("display")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            config_field = display.clone();
            let empty = Value::Object(Map::new());
            let outcome = found.get("outcome").unwrap_or(&empty);
            let (found_keys, note) = from_outcome(&display, outcome);
            if found_keys.is_empty() {
                config_error = note;
            } else {
                let count = found_keys.len();
                for (depot, key) in found_keys {
                    let key_value = json!(depot);
                    if !keys.contains(&key_value)? {
                        keys.set(key_value.clone(), json!(key))?;
                        origins.set(key_value, json!("config.vdf"))?;
                    }
                }
                log_note = json!(format!("depot keys: {count} from {note}"));
            }
        }
    }

    let mut missing: Vec<Value> = Vec::new();
    if let Some(want) = &wanted
        && is_truthy(want)
    {
        for item in sequence_items(want)? {
            let hash = hash_key(&item).ok_or_else(|| unhashable(&item))?;
            if !keys.contains_hash(&hash) {
                missing.push(item);
            }
        }
    }

    Ok(json!({
        "keys": keys.encoded(),
        "origins": origins.encoded(),
        "config_vdf": config_field,
        "config_vdf_error": config_error,
        "missing": missing,
        "$log_note": log_note,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_config_vdf_hint() {
        let dir = std::env::temp_dir().join(format!("depotkeys-rs-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("config.vdf");
        std::fs::write(&file, b"").unwrap();
        let hint = file.display().to_string();
        assert_eq!(find_config_vdf(&hint), Some(file.clone()));
        let missing = dir.join("missing.vdf").display().to_string();
        assert_eq!(find_config_vdf(&missing), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
