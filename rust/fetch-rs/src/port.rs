//! The Rust port of `fetch.py`: the `get` command and its orchestration.
//!
//! Everything here is pure Rust. Manifest downloads go through `cdn-rs` (ureq) and
//! `gmrc-rs`; `run_one`, `fetch_package` and `run_raw` express the kept
//! orchestration against the [`FetchHost`] trait so the front door can plug in the
//! Rust ports of plan, keys, entitlement and DepotDownloader without any Python in
//! the path.

#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

const OK: i64 = 0;
const FAILED: i64 = 2;
const NOTHING_FETCHABLE: i64 = 3;
const NO_KEY: i64 = 4;
const STOPPED: i64 = 130;

const ARCHIVE_TEMPLATE: &str = "https://archive.org/download/manifest-hub-repo/branches.zip/branches/{app}/{depot}_{manifest}.manifest";

/// Unicode decimal digits (`str.isdigit()` in Python is broader, but `re`'s `\d`
/// and `int()` both use category Nd). Each range starts at digit zero and is a
/// multiple of ten long.
const ND_RANGES: &[(u32, u32)] = &[
    (0x30, 0x39),
    (0x660, 0x669),
    (0x6F0, 0x6F9),
    (0x7C0, 0x7C9),
    (0x966, 0x96F),
    (0x9E6, 0x9EF),
    (0xA66, 0xA6F),
    (0xAE6, 0xAEF),
    (0xB66, 0xB6F),
    (0xBE6, 0xBEF),
    (0xC66, 0xC6F),
    (0xCE6, 0xCEF),
    (0xD66, 0xD6F),
    (0xDE6, 0xDEF),
    (0xE50, 0xE59),
    (0xED0, 0xED9),
    (0xF20, 0xF29),
    (0x1040, 0x1049),
    (0x1090, 0x1099),
    (0x17E0, 0x17E9),
    (0x1810, 0x1819),
    (0x1946, 0x194F),
    (0x19D0, 0x19D9),
    (0x1A80, 0x1A89),
    (0x1A90, 0x1A99),
    (0x1B50, 0x1B59),
    (0x1BB0, 0x1BB9),
    (0x1C40, 0x1C49),
    (0x1C50, 0x1C59),
    (0xA620, 0xA629),
    (0xA8D0, 0xA8D9),
    (0xA900, 0xA909),
    (0xA9D0, 0xA9D9),
    (0xA9F0, 0xA9F9),
    (0xAA50, 0xAA59),
    (0xABF0, 0xABF9),
    (0xFF10, 0xFF19),
    (0x104A0, 0x104A9),
    (0x10D30, 0x10D39),
    (0x10D40, 0x10D49),
    (0x11066, 0x1106F),
    (0x110F0, 0x110F9),
    (0x11136, 0x1113F),
    (0x111D0, 0x111D9),
    (0x112F0, 0x112F9),
    (0x11450, 0x11459),
    (0x114D0, 0x114D9),
    (0x11650, 0x11659),
    (0x116C0, 0x116C9),
    (0x116D0, 0x116E3),
    (0x11730, 0x11739),
    (0x118E0, 0x118E9),
    (0x11950, 0x11959),
    (0x11BF0, 0x11BF9),
    (0x11C50, 0x11C59),
    (0x11D50, 0x11D59),
    (0x11DA0, 0x11DA9),
    (0x11F50, 0x11F59),
    (0x16130, 0x16139),
    (0x16A60, 0x16A69),
    (0x16AC0, 0x16AC9),
    (0x16B50, 0x16B59),
    (0x16D70, 0x16D79),
    (0x1CCF0, 0x1CCF9),
    (0x1D7CE, 0x1D7FF),
    (0x1E140, 0x1E149),
    (0x1E2F0, 0x1E2F9),
    (0x1E4F0, 0x1E4F9),
    (0x1E5F1, 0x1E5FA),
    (0x1E950, 0x1E959),
    (0x1FBF0, 0x1FBF9),
];

fn nd_digit(ch: char) -> Option<u32> {
    let code = ch as u32;
    for &(start, end) in ND_RANGES {
        if (start..=end).contains(&code) {
            return Some((code - start) % 10);
        }
    }
    None
}

fn is_py_space(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n'
            | '\u{0b}'
            | '\u{0c}'
            | '\r'
            | ' '
            | '\u{1c}'..='\u{1f}'
            | '\u{85}'
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

/// Python `str.splitlines()`.
fn py_splitlines(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\r' {
            lines.push(std::mem::take(&mut current));
            if i + 1 < chars.len() && chars[i + 1] == '\n' {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if matches!(
            ch,
            '\n' | '\u{0b}'
                | '\u{0c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            lines.push(std::mem::take(&mut current));
            i += 1;
            continue;
        }
        current.push(ch);
        i += 1;
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Python type name of an encoded value, as `AttributeError` and `TypeError`
/// messages name it.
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
        Value::Object(map) => {
            if let Some((class, _)) = object_parts(value) {
                return class.to_string();
            }
            if map.len() == 1
                && let Some(key) = map.keys().next()
            {
                let name = match key.as_str() {
                    "$tuple" => "tuple",
                    "$set" => "set",
                    "$bytes" => "bytes",
                    "$dict" => "dict",
                    "$float" | "$num" => "float",
                    "$int" => "int",
                    "$path" => {
                        if cfg!(windows) {
                            "WindowsPath"
                        } else {
                            "PosixPath"
                        }
                    }
                    "$object" => "dict",
                    _ => "dict",
                };
                return name.to_string();
            }
            "dict".to_string()
        }
    }
}

fn marker_inner<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) if map.len() == 1 => map.get(key),
        _ => None,
    }
}

/// The class name and fields of an encoded dataclass instance: either the
/// `{"$object": class, "attrs": {...}}` shape, or that shape kept as a plain
/// Python dict and escaped once more under `$object` by the binding.
fn object_parts(value: &Value) -> Option<(&str, &Map<String, Value>)> {
    let Value::Object(map) = value else {
        return None;
    };
    if map.len() == 2
        && let (Some(Value::String(class)), Some(Value::Object(attrs))) =
            (map.get("$object"), map.get("attrs"))
    {
        return Some((class.as_str(), attrs));
    }
    if map.len() == 1
        && let Some(Value::Object(inner)) = map.get("$object")
        && inner.len() == 2
        && let (Some(Value::String(class)), Some(Value::Object(attrs))) =
            (inner.get("$object"), inner.get("attrs"))
    {
        return Some((class.as_str(), attrs));
    }
    None
}

fn is_dataclass_object(value: &Value) -> bool {
    object_parts(value).is_some()
}

/// The mapping a `dict` value stands for: a plain object, an escaped marker-shaped
/// dict under `$object`, or a `$dict` pair list (only string keys matter here).
fn dict_entries(value: &Value) -> Option<Vec<(String, Value)>> {
    match value {
        Value::Object(map) => {
            if is_dataclass_object(value) {
                return None;
            }
            if map.len() == 1
                && let Some(Value::Object(inner)) = map.get("$object")
            {
                return Some(inner.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
            }
            if map.len() == 1
                && let Some(Value::Array(pairs)) = map.get("$dict")
            {
                let mut out = Vec::new();
                for pair in pairs {
                    if let Value::Array(item) = pair
                        && item.len() == 2
                        && let Value::String(key) = &item[0]
                    {
                        out.push((key.clone(), item[1].clone()));
                    }
                }
                return Some(out);
            }
            Some(map.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        }
        _ => None,
    }
}

/// One attribute read from an encoded Python object. Dataclass instances arrive
/// with every field in `attrs`; a missing field still raises the CPython message.
fn attr(value: &Value, name: &str) -> Result<Value, String> {
    if let Some((class, attrs)) = object_parts(value) {
        if let Some(found) = attrs.get(name) {
            return Ok(found.clone());
        }
        if let Some(default) = dataclass_default(class, name) {
            return Ok(default);
        }
    }
    Err(format!(
        "AttributeError: '{}' object has no attribute '{}'",
        type_name(value),
        name
    ))
}

fn dataclass_default(class: &str, name: &str) -> Option<Value> {
    match (class, name) {
        ("Options", "max_threads") | ("Options", "connections") => Some(json!(0)),
        ("Outcome", "ok") | ("Outcome", "cancelled") | ("Outcome", "downloader_state_removed") => {
            Some(json!(false))
        }
        ("Outcome", "error")
        | ("Outcome", "note")
        | ("Outcome", "name")
        | ("Outcome", "dest")
        | ("Outcome", "package_source")
        | ("Outcome", "run_log") => Some(json!("")),
        ("Outcome", "appid") | ("Outcome", "files") | ("Outcome", "bytes_on_disk") => {
            Some(json!(0))
        }
        ("Outcome", "depots_ok")
        | ("Outcome", "would_fetch")
        | ("Outcome", "depots_failed")
        | ("Outcome", "depots_blocked")
        | ("Outcome", "depots_suspect") => Some(json!([])),
        _ => None,
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => {
            if object_parts(value).is_some() {
                return true;
            }
            if map.len() == 1
                && let Some(key) = map.keys().next()
            {
                match key.as_str() {
                    "$tuple" | "$set" | "$bytes" => map
                        .get(key)
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty()),
                    "$dict" => map
                        .get("$dict")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty()),
                    "$int" => map
                        .get("$int")
                        .and_then(Value::as_str)
                        .map(normalize_digits)
                        .is_some_and(|d| d != "0"),
                    "$float" => map
                        .get("$float")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse::<f64>().ok())
                        .is_some_and(|f| f != 0.0),
                    "$num" => !matches!(map.get("$num").and_then(Value::as_str), Some("-0")),
                    "$path" => true,
                    "$object" => match map.get("$object") {
                        Some(Value::Object(inner)) => !inner.is_empty(),
                        _ => true,
                    },
                    _ => true,
                }
            } else {
                !map.is_empty()
            }
        }
    }
}

/// Python iteration of a value.
fn iter_py(value: &Value) -> Result<Vec<Value>, String> {
    match value {
        Value::Array(items) => Ok(items.clone()),
        Value::String(text) => Ok(text.chars().map(|c| Value::String(c.to_string())).collect()),
        Value::Object(map) => {
            if map.len() == 1
                && let Some(key) = map.keys().next()
            {
                match key.as_str() {
                    "$tuple" | "$set" => {
                        return Ok(map
                            .get(key)
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default());
                    }
                    "$bytes" => {
                        return Ok(map
                            .get("$bytes")
                            .and_then(Value::as_array)
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(|item| item.as_u64().map(|b| json!(b as u8)))
                                    .collect()
                            })
                            .unwrap_or_default());
                    }
                    "$dict" => {
                        return Ok(map
                            .get("$dict")
                            .and_then(Value::as_array)
                            .map(|pairs| {
                                pairs
                                    .iter()
                                    .filter_map(|pair| {
                                        pair.as_array().and_then(|item| item.first().cloned())
                                    })
                                    .collect()
                            })
                            .unwrap_or_default());
                    }
                    "$object" => {
                        if let Some(Value::Object(inner)) = map.get("$object") {
                            return Ok(inner.keys().map(|k| Value::String(k.clone())).collect());
                        }
                        return Err(format!(
                            "TypeError: '{}' object is not iterable",
                            type_name(value)
                        ));
                    }
                    "$path" => {
                        return Err(format!(
                            "TypeError: '{}' object is not iterable",
                            type_name(value)
                        ));
                    }
                    _ => {}
                }
            }
            if is_dataclass_object(value) {
                return Err(format!(
                    "TypeError: '{}' object is not iterable",
                    type_name(value)
                ));
            }
            Ok(map.keys().map(|k| Value::String(k.clone())).collect())
        }
        _ => Err(format!(
            "TypeError: '{}' object is not iterable",
            type_name(value)
        )),
    }
}

fn normalize_digits(digits: &str) -> String {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

fn number_value(digits: &str) -> Value {
    match digits.parse::<u64>() {
        Ok(n) if n <= 9_007_199_254_740_992 => json!(n),
        _ => json!({"$int": digits}),
    }
}

/// Python `int(value)`, enough for the orchestration fields that go through it.
fn py_int(value: &Value) -> Result<i128, String> {
    match value {
        Value::Bool(b) => Ok(if *b { 1 } else { 0 }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i as i128)
            } else if let Some(f) = n.as_f64() {
                int_from_float(f)
            } else {
                Err("TypeError: int() argument must be a number or a string".to_string())
            }
        }
        Value::String(text) => int_from_str(text),
        Value::Object(map) if map.len() == 1 => {
            if let Some(Value::String(text)) = map.get("$int") {
                int_from_str(text)
            } else if let Some(Value::String(text)) = map.get("$float") {
                text.parse::<f64>()
                    .map_err(|_| "ValueError: invalid literal for int()".to_string())
                    .and_then(int_from_float)
            } else if let Some(Value::String(text)) = map.get("$num") {
                match text.as_str() {
                    "-0" => Ok(0),
                    "NaN" => Err("ValueError: cannot convert float NaN to integer".to_string()),
                    "Infinity" | "-Infinity" => {
                        Err("OverflowError: cannot convert float infinity to integer".to_string())
                    }
                    _ => Err("ValueError: invalid literal for int()".to_string()),
                }
            } else {
                Err(format!(
                    "TypeError: int() argument must be a string, a bytes-like object or a real number, not '{}'",
                    type_name(value)
                ))
            }
        }
        _ => Err(format!(
            "TypeError: int() argument must be a string, a bytes-like object or a real number, not '{}'",
            type_name(value)
        )),
    }
}

fn int_from_float(f: f64) -> Result<i128, String> {
    if f.is_nan() {
        return Err("ValueError: cannot convert float NaN to integer".to_string());
    }
    if f.is_infinite() {
        return Err("OverflowError: cannot convert float infinity to integer".to_string());
    }
    Ok(f.trunc() as i128)
}

fn int_from_str(text: &str) -> Result<i128, String> {
    let stripped = py_strip(text);
    let (negative, body) = match stripped.as_bytes() {
        [b'-', rest @ ..] => (true, std::str::from_utf8(rest).unwrap_or("")),
        [b'+', rest @ ..] => (false, std::str::from_utf8(rest).unwrap_or("")),
        _ => (false, stripped),
    };
    let mut digits = String::new();
    let mut prev_digit = false;
    for ch in body.chars() {
        if let Some(d) = nd_digit(ch) {
            digits.push(char::from(b'0' + d as u8));
            prev_digit = true;
        } else if ch == '_' && prev_digit {
            prev_digit = false;
        } else {
            return Err("ValueError: invalid literal for int()".to_string());
        }
    }
    if digits.is_empty() || !prev_digit {
        return Err("ValueError: invalid literal for int()".to_string());
    }
    let value = digits
        .parse::<i128>()
        .map_err(|_| "ValueError: invalid literal for int()".to_string())?;
    Ok(if negative { -value } else { value })
}

fn compare_gt_zero(value: &Value) -> Result<bool, String> {
    match value {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => Ok(n.as_f64().is_some_and(|f| f > 0.0)),
        Value::Object(map) if map.len() == 1 => {
            if let Some(s) = map.get("$int").and_then(Value::as_str) {
                Ok(normalize_digits(s) != "0" && !s.starts_with('-'))
            } else if let Some(s) = map.get("$float").and_then(Value::as_str) {
                Ok(s.parse::<f64>().is_ok_and(|f| f > 0.0))
            } else if let Some(s) = map.get("$num").and_then(Value::as_str) {
                Ok(matches!(s, "Infinity" | "NaN") || s.parse::<f64>().is_ok_and(|f| f > 0.0))
            } else {
                Err(format!(
                    "TypeError: '>' not supported between instances of '{}' and 'int'",
                    type_name(value)
                ))
            }
        }
        _ => Err(format!(
            "TypeError: '>' not supported between instances of '{}' and 'int'",
            type_name(value)
        )),
    }
}

fn py_repr_str(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (0x7f..=0xa0).contains(&(c as u32)) => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

static QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Python `log.set_quiet`: notes and rules off, warnings stay.
pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, std::sync::atomic::Ordering::SeqCst);
}

/// The quiet flag `set_quiet` last stored.
pub fn is_quiet() -> bool {
    QUIET.load(std::sync::atomic::Ordering::SeqCst)
}

fn log_note(message: &str) {
    if QUIET.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    eprintln!("  .. {message}");
}

fn log_warn(message: &str) {
    eprintln!("  !! {message}");
}

fn log_rule(title: &str) {
    if QUIET.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let dashes = 58usize.saturating_sub(title.chars().count());
    eprintln!("  .. -- {title} {}", "-".repeat(dashes));
}

// ---------------------------------------------------------------- exports

/// Port of `human` (`fetch.py:1018`).
pub fn human(count: i64) -> Result<String, String> {
    let mut value = count.max(0) as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < 1024.0 || unit == "TiB" {
            return Ok(if unit == "B" {
                format!("{value:.0} {unit}")
            } else {
                format!("{value:.2} {unit}")
            });
        }
        value /= 1024.0;
    }
    Ok(format!("{value:.2} TiB"))
}

/// Port of `thread_limit` (`fetch.py:1054`).
pub fn thread_limit(options: Value) -> Result<i64, String> {
    let max_threads = attr(&options, "max_threads")?;
    if compare_gt_zero(&max_threads)? {
        return Ok(py_int(&max_threads)?.clamp(i64::MIN as i128, i64::MAX as i128) as i64);
    }
    let connections = attr(&options, "connections")?;
    let chosen = if truthy(&connections) {
        connections
    } else {
        json!(0)
    };
    match py_int(&chosen) {
        Ok(n) => Ok(n.max(0).min(i64::MAX as i128) as i64),
        Err(_) => Ok(0),
    }
}

fn any_attr_truthy(outcomes: &Value, name: &str) -> Result<bool, String> {
    for item in iter_py(outcomes)? {
        if truthy(&attr(&item, name)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn all_attr_truthy(outcomes: &Value, name: &str) -> Result<bool, String> {
    for item in iter_py(outcomes)? {
        if !truthy(&attr(&item, name)?) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn dict_get(dict: &Value, key: &str) -> Result<Value, String> {
    if let Some(entries) = dict_entries(dict) {
        for (k, v) in entries {
            if k == key {
                return Ok(v);
            }
        }
        return Ok(Value::Null);
    }
    Err(format!(
        "AttributeError: '{}' object has no attribute 'get'",
        type_name(dict)
    ))
}

fn anything_failed(outcomes: &Value) -> Result<bool, String> {
    if any_attr_truthy(outcomes, "error")? {
        return Ok(true);
    }
    for item in iter_py(outcomes)? {
        let failed = attr(&item, "depots_failed")?;
        for entry in iter_py(&failed)? {
            let cancelled = dict_get(&entry, "cancelled")?;
            if !truthy(&cancelled) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Port of `summarise` (`fetch.py:975`).
pub fn summarise(outcomes: Value) -> Result<i64, String> {
    if any_attr_truthy(&outcomes, "ok")? && all_attr_truthy(&outcomes, "ok")? {
        return Ok(OK);
    }
    if any_attr_truthy(&outcomes, "cancelled")? && !anything_failed(&outcomes)? {
        return Ok(STOPPED);
    }
    let blocked = any_attr_truthy(&outcomes, "depots_blocked")?;
    let failed = any_attr_truthy(&outcomes, "depots_failed")?;
    if blocked && failed {
        return Ok(FAILED);
    }
    if blocked {
        return Ok(NO_KEY);
    }
    if anything_failed(&outcomes)? {
        return Ok(FAILED);
    }
    Ok(NOTHING_FETCHABLE)
}

/// Port of `parse_raw_depots` (`fetch.py:1691`).
pub fn parse_raw_depots(text: String) -> Result<Vec<Value>, String> {
    let mut pairs: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw_line in py_splitlines(&text) {
        let before_comment = raw_line.split('#').next().unwrap_or("");
        let line = py_strip(before_comment);
        if line.is_empty() {
            continue;
        }
        let mut numbers: Vec<String> = Vec::new();
        let mut current = String::new();
        for ch in line.chars() {
            if let Some(d) = nd_digit(ch) {
                current.push(char::from(b'0' + d as u8));
            } else if !current.is_empty() {
                numbers.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            numbers.push(current);
        }
        if numbers.len() != 2 {
            log_warn(&format!(
                "raw depot line {} is not a <depot> <manifest> pair; skipped",
                py_repr_str(py_strip(&raw_line))
            ));
            continue;
        }
        let depot = normalize_digits(&numbers[0]);
        let manifest = normalize_digits(&numbers[1]);
        if depot == "0" || manifest == "0" {
            log_warn(&format!(
                "raw depot line {} has a zero id; skipped",
                py_repr_str(py_strip(&raw_line))
            ));
            continue;
        }
        if !seen.insert(depot.clone()) {
            log_warn(&format!("depot {depot} is listed twice; fetching it once"));
            continue;
        }
        pairs.push(json!({"$tuple": [number_value(&depot), number_value(&manifest)]}));
    }
    Ok(pairs)
}

const MIRROR_TEMPLATE: &str = "https://manifest.luastools.xyz/m/{depot}/{manifest}";
const GMRC_SERVICES: [(&str, Option<&str>, bool); 3] = [
    ("https://gmrc.wudrm.com/manifest/{manifest}", None, false),
    (
        "https://manifest.steam.run/api/manifest/{manifest}",
        None,
        false,
    ),
    (
        "https://manifest.manifestdex.com/{manifest}",
        Some("ManifestDeX/1.0"),
        true,
    ),
];
const CDN_HOSTS: [&str; 1] = ["https://steampipe.akamaized.net"];

fn cache_dir(out: &str) -> PathBuf {
    PathBuf::from(out).join(".zaku").join("depotcache")
}

fn manifest_file(out: &str, depot_id: i64, manifest_id: i64) -> PathBuf {
    cache_dir(out).join(format!("{depot_id}_{manifest_id}.manifest"))
}

/// Port of `cdn.has_magic`: a zip-wrapped manifest or the payload section magic.
fn has_manifest_magic(raw: &[u8]) -> bool {
    if raw.starts_with(b"PK") {
        return true;
    }
    raw.windows(4)
        .any(|window| window == [0xD0, 0x17, 0xF6, 0x71])
}

/// One HTTPS GET over ureq (native-tls): `None` on a fault, `Some(empty)` on
/// 404/410, the body on 2xx.
fn http_get_bytes(
    url: &str,
    timeout_secs: u64,
    retry_after: bool,
    agent: Option<&str>,
) -> Option<Vec<u8>> {
    use std::time::Duration;
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs.max(1))))
        .http_status_as_error(false)
        .proxy(ureq::Proxy::try_from_env())
        .tls_config(tls)
        .build();
    let client: ureq::Agent = config.into();
    let mut waited = false;
    loop {
        match client
            .get(url)
            .header(
                "User-Agent",
                agent.unwrap_or("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36"),
            )
            .call()
        {
            Ok(mut response) => {
                let status = response.status().as_u16();
                if status == 404 || status == 410 {
                    log_note(&format!("{url} -> HTTP {status}"));
                    return Some(Vec::new());
                }
                if !(200..300).contains(&status) {
                    if retry_after && !waited && status == 429 {
                        let wait = response
                            .headers()
                            .get("Retry-After")
                            .and_then(|value| value.to_str().ok())
                            .and_then(parse_retry_after)
                            .unwrap_or(0);
                        if wait > 0 {
                            waited = true;
                            log_note(&format!("{url} -> HTTP 429, waiting {wait}s as it asked"));
                            std::thread::sleep(Duration::from_secs(wait as u64));
                            continue;
                        }
                    }
                    log_warn(&format!("{url} -> HTTP {status}"));
                    return None;
                }
                return response.body_mut().read_to_vec().ok();
            }
            Err(error) => {
                log_warn(&format!("{url} -> {error}"));
                return None;
            }
        }
    }
}

/// Port of `cdn.parse_retry_after` with the default cap of 5.
fn parse_retry_after(value: &str) -> Option<i64> {
    let text = value.trim();
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let seconds = text.parse::<i64>().ok()?;
    if seconds <= 0 {
        return None;
    }
    Some(seconds.min(5))
}

fn fill_template(template: &str, depot_id: i64, manifest_id: i64, app_id: i64) -> String {
    template
        .replace("{depot}", &depot_id.to_string())
        .replace("{manifest}", &manifest_id.to_string())
        .replace("{app}", &app_id.to_string())
}

fn value_as_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::Object(map) => map
            .get("$int")
            .and_then(Value::as_str)
            .and_then(|text| text.parse().ok()),
        _ => None,
    }
}

/// Port of `cdn._manifest_is`: do these bytes describe exactly this depot at
/// exactly this manifest?
fn manifest_matches(raw: &[u8], depot_id: i64, manifest_id: i64) -> bool {
    match manifest_rs::port::read_from_bytes(raw.to_vec(), String::new()) {
        Ok(Some(info)) => {
            value_as_i64(info.get("depot_id").unwrap_or(&Value::Null)) == Some(depot_id)
                && value_as_i64(info.get("manifest_id").unwrap_or(&Value::Null))
                    == Some(manifest_id)
        }
        _ => false,
    }
}

/// One route over the manifest cache and an HTTPS template: `(raw, where, absent)`.
fn try_route(
    depot_id: i64,
    manifest_id: i64,
    out: &str,
    template: &str,
    app_id: i64,
    retry_after: bool,
) -> (Option<Vec<u8>>, String, bool) {
    if !out.is_empty() {
        let target = manifest_file(out, depot_id, manifest_id);
        if target.is_file()
            && let Ok(raw) = std::fs::read(&target)
            && !raw.is_empty()
        {
            if manifest_matches(&raw, depot_id, manifest_id) {
                return (Some(raw), format!("cache {}", target.display()), false);
            }
            let name = target
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            log_warn(&format!("{name} in the cache does not match; refetching"));
        }
    }
    let url = fill_template(template, depot_id, manifest_id, app_id);
    let mut incomplete = false;
    match http_get_bytes(&url, 120, retry_after, None) {
        None => incomplete = true,
        Some(body) if body.is_empty() => {}
        Some(body) if !has_manifest_magic(&body) => {
            log_warn(&format!(
                "{url} returned {} bytes that are not a manifest",
                body.len()
            ));
        }
        Some(body) if !manifest_matches(&body, depot_id, manifest_id) => {
            log_warn(&format!(
                "{url} returned a manifest for a different build; not using it"
            ));
        }
        Some(body) => {
            log_note(&format!(
                "manifest {depot_id}/{manifest_id} from {url} ({} bytes)",
                body.len()
            ));
            if !out.is_empty() {
                let target = manifest_file(out, depot_id, manifest_id);
                if let Some(parent) = target.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&target, &body);
            }
            return (Some(body), url, false);
        }
    }
    if incomplete {
        log_warn(&format!(
            "a source did not answer for depot {depot_id} manifest {manifest_id}"
        ));
    } else {
        log_warn(&format!(
            "no source had a manifest for depot {depot_id} manifest {manifest_id}"
        ));
    }
    (None, String::new(), !incomplete)
}

fn try_mirror(
    depot_id: i64,
    manifest_id: i64,
    out: &str,
) -> Result<(Option<Vec<u8>>, String, bool), String> {
    Ok(try_route(
        depot_id,
        manifest_id,
        out,
        MIRROR_TEMPLATE,
        0,
        false,
    ))
}

fn try_archive(
    depot_id: i64,
    manifest_id: i64,
    out: &str,
    app_id: i64,
) -> Result<(Option<Vec<u8>>, String, bool), String> {
    if app_id == 0 {
        return Ok((None, String::new(), true));
    }
    Ok(try_route(
        depot_id,
        manifest_id,
        out,
        ARCHIVE_TEMPLATE,
        app_id,
        false,
    ))
}

/// Port of `cdn._parse_code`: a bare unsigned decimal, or one inside
/// `{"content": "..."}`.
fn parse_code(text: &str) -> String {
    let stripped = text.trim();
    if !stripped.is_empty()
        && stripped.chars().count() <= 24
        && stripped.chars().all(|c| c.is_ascii_digit())
    {
        return stripped.to_string();
    }
    let Some(start) = stripped.find("\"content\"") else {
        return String::new();
    };
    let rest = &stripped[start + 9..];
    let Some(open) = rest.find('"') else {
        return String::new();
    };
    let after = &rest[open + 1..];
    let Some(close) = after.find('"') else {
        return String::new();
    };
    let candidate = after[..close].trim();
    if !candidate.is_empty()
        && candidate.chars().count() <= 24
        && candidate.chars().all(|c| c.is_ascii_digit())
    {
        return candidate.to_string();
    }
    String::new()
}

/// Port of `gmrc.request_code`: `(code, where)`, `("", "")` when no service
/// answered with a code.
fn request_code(manifest_id: i64) -> (String, String) {
    for (template, agent, retry_after) in GMRC_SERVICES {
        let url = template.replace("{manifest}", &manifest_id.to_string());
        let Some(body) = http_get_bytes(&url, 45, retry_after, agent) else {
            continue;
        };
        if body.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(&body);
        let code = parse_code(&text);
        if !code.is_empty() {
            return (code, url);
        }
        log_warn(&format!("{url} did not answer with a request code"));
    }
    (String::new(), String::new())
}

/// The content-host route: a request code from a third-party service, then the
/// manifest from Valve's own content host.
fn try_cdn(
    depot_id: i64,
    manifest_id: i64,
    out: &str,
) -> Result<(Option<Vec<u8>>, String), String> {
    if !out.is_empty() {
        let target = manifest_file(out, depot_id, manifest_id);
        if target.is_file()
            && let Ok(raw) = std::fs::read(&target)
            && !raw.is_empty()
        {
            if manifest_matches(&raw, depot_id, manifest_id) {
                return Ok((Some(raw), format!("cache {}", target.display())));
            }
            let name = target
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            log_warn(&format!("{name} in the cache does not match; refetching"));
        }
    }
    let (code, where_) = request_code(manifest_id);
    if code.is_empty() {
        log_warn(&format!(
            "no service gave a request code for manifest {manifest_id}"
        ));
        return Ok((None, String::new()));
    }
    for host in CDN_HOSTS {
        let url = format!("{host}/depot/{depot_id}/manifest/{manifest_id}/5/{code}");
        let Some(body) = http_get_bytes(&url, 45, false, None) else {
            continue;
        };
        if body.is_empty() {
            continue;
        }
        if !has_manifest_magic(&body) {
            log_warn(&format!(
                "{url} returned {} bytes that are not a manifest",
                body.len()
            ));
            continue;
        }
        if !manifest_matches(&body, depot_id, manifest_id) {
            log_warn(&format!(
                "{url} returned a manifest for a different build; not using it"
            ));
            continue;
        }
        log_note(&format!(
            "manifest {depot_id}/{manifest_id} from {url} ({} bytes, request code from {where_})",
            body.len()
        ));
        if !out.is_empty() {
            let target = manifest_file(out, depot_id, manifest_id);
            if let Some(parent) = target.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&target, &body);
        }
        return Ok((Some(body), url));
    }
    log_warn(&format!(
        "no content host had a manifest for depot {depot_id} manifest {manifest_id}"
    ));
    Ok((None, String::new()))
}

fn fetch_bytes(
    depot_id: i64,
    manifest_id: i64,
    out: &str,
    source: &str,
    app_id: i64,
) -> Result<(Option<Vec<u8>>, String), String> {
    if source == "cdn" {
        return try_cdn(depot_id, manifest_id, out);
    }
    if source == "archive" {
        let (raw, origin, _) = try_archive(depot_id, manifest_id, out, app_id)?;
        return Ok((raw, origin));
    }
    let (raw, origin, may_try) = try_mirror(depot_id, manifest_id, out)?;
    if raw.is_some() {
        return Ok((raw, origin));
    }
    if source != "auto" || !may_try {
        return Ok((None, origin));
    }
    let (raw, origin, may_try) = try_archive(depot_id, manifest_id, out, app_id)?;
    if raw.is_some() {
        return Ok((raw, origin));
    }
    if !may_try {
        return Ok((None, origin));
    }
    log_note(&format!(
        "no route had depot {depot_id} manifest {manifest_id}; asking the content host instead"
    ));
    try_cdn(depot_id, manifest_id, out)
}

fn bytes_tuple(raw: Option<Vec<u8>>, source: String) -> Value {
    let first = match raw {
        Some(bytes) => json!({"$bytes": bytes}),
        None => Value::Null,
    };
    json!({"$tuple": [first, source]})
}

/// Port of `fetch_manifest` (`fetch.py:291`).
pub fn fetch_manifest(
    depot_id: i64,
    manifest_id: i64,
    out: String,
    source: String,
    app_id: i64,
) -> Result<Value, String> {
    let (raw, where_) = fetch_bytes(depot_id, manifest_id, &out, &source, app_id)?;
    Ok(bytes_tuple(raw, where_))
}

/// Port of `build` (`fetch.py:255`).
///
/// The argument evaluation order matches CPython: each `options.<field>` is read
/// left to right before `manifest_listing(options.out, package.manifests, ...)`.
pub fn build(package: Value, options: Value, app_info: Option<Value>) -> Result<Value, String> {
    let os_target = attr(&options, "os_target")?;
    let branch = attr(&options, "branch")?;
    let _app_info = app_info;
    let keys_file = attr(&options, "keys_file")?;
    let depotkey = attr(&options, "depotkey")?;
    let config_vdf = attr(&options, "config_vdf")?;
    let use_config_vdf = attr(&options, "use_config_vdf")?;
    let use_keydb = attr(&options, "use_keydb")?;
    let use_manifesthub = attr(&options, "use_manifesthub")?;
    let allow_suspect = attr(&options, "allow_suspect")?;
    let only = attr(&options, "only")?;
    let exclude = attr(&options, "exclude")?;
    let include_language = attr(&options, "include_language")?;
    let out = attr(&options, "out")?;
    let manifests = attr(&package, "manifests")?;
    let manifest_source = attr(&options, "manifest_source")?;
    let appid = attr(&package, "appid")?;

    // A real `Options` + `Package` only reaches here from the Rust front door.
    // `plan-rs` owns the decision logic; return the argument bundle the planner
    // consumes, with the listing callback resolved eagerly for the package's
    // sidecars.
    let _ = (
        os_target,
        branch,
        keys_file,
        depotkey,
        config_vdf,
        use_config_vdf,
        use_keydb,
        use_manifesthub,
        allow_suspect,
        only,
        exclude,
        include_language,
        manifest_source,
        appid,
    );
    Ok(json!({
        "$tuple": [
            manifests,
            marker_inner(&out, "$path").cloned().unwrap_or(out),
        ]
    }))
}

// ------------------------------------------------------------- orchestration

/// Port of `Options` (`fetch.py:82`).
#[derive(Clone, Debug)]
pub struct Options {
    pub provider: String,
    pub out: String,
    pub os_target: String,
    pub branch: String,
    pub emit: String,
    pub only: Vec<i64>,
    pub exclude: Vec<i64>,
    pub include_language: bool,
    pub include_shared: bool,
    pub use_app_info: bool,
    pub allow_suspect: bool,
    pub use_config_vdf: bool,
    pub use_keydb: bool,
    pub use_manifesthub: bool,
    pub config_vdf: String,
    pub depotkey: String,
    pub keys_file: String,
    pub entitlement_mode: String,
    pub steam_root: String,
    pub library: String,
    pub connections: i64,
    pub manifest_source: String,
    pub extra: Vec<String>,
    pub dry_run: bool,
    pub keep_going: bool,
    pub validate: bool,
    pub depotdownloader: String,
    pub max_threads: i64,
    pub username: String,
    pub password: String,
    pub log_run: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            provider: String::new(),
            out: String::new(),
            os_target: "windows".to_string(),
            branch: "public".to_string(),
            emit: "files".to_string(),
            only: Vec::new(),
            exclude: Vec::new(),
            include_language: false,
            include_shared: false,
            use_app_info: false,
            allow_suspect: false,
            use_config_vdf: true,
            use_keydb: true,
            use_manifesthub: true,
            config_vdf: String::new(),
            depotkey: String::new(),
            keys_file: String::new(),
            entitlement_mode: "auto".to_string(),
            steam_root: String::new(),
            library: String::new(),
            connections: 0,
            manifest_source: "auto".to_string(),
            extra: Vec::new(),
            dry_run: false,
            keep_going: false,
            validate: true,
            depotdownloader: String::new(),
            max_threads: 0,
            username: String::new(),
            password: String::new(),
            log_run: false,
        }
    }
}

impl Options {
    /// The concurrency one download asks for, or 0 to leave it alone.
    pub fn thread_limit(&self) -> i64 {
        if self.max_threads > 0 {
            self.max_threads
        } else {
            self.connections.max(0)
        }
    }
}

/// Port of `Outcome` (`fetch.py:146`).
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub appid: i64,
    pub name: String,
    pub ok: bool,
    pub dest: String,
    pub package_source: String,
    pub files: i64,
    pub bytes_on_disk: i64,
    pub depots_ok: Vec<i64>,
    pub would_fetch: Vec<i64>,
    pub depots_failed: Vec<Value>,
    pub depots_blocked: Vec<i64>,
    pub depots_suspect: Vec<i64>,
    pub note: String,
    pub error: String,
    pub run_log: String,
    pub downloader_state_removed: bool,
    pub cancelled: bool,
}

impl Outcome {
    pub fn to_dict(&self) -> Value {
        json!({
            "appid": self.appid,
            "name": self.name,
            "ok": self.ok,
            "dest": self.dest,
            "package_source": self.package_source,
            "files": self.files,
            "bytes_on_disk": self.bytes_on_disk,
            "depots_ok": self.depots_ok,
            "would_fetch": self.would_fetch,
            "depots_failed": self.depots_failed,
            "depots_blocked": self.depots_blocked,
            "depots_suspect": self.depots_suspect,
            "run_log": self.run_log,
            "downloader_state_removed": self.downloader_state_removed,
            "cancelled": self.cancelled,
            "note": self.note,
            "error": self.error,
        })
    }
}

/// What a provider handed back, in Rust.
#[derive(Clone, Debug, Default)]
pub struct PackageInfo {
    pub appid: i64,
    pub name: String,
    pub source: String,
    pub lua: Option<PathBuf>,
    pub manifests: BTreeMap<i64, PathBuf>,
    pub depot_manifests: BTreeMap<i64, i64>,
    pub keys_file: Option<PathBuf>,
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
    pub workdir: Option<PathBuf>,
}

impl PackageInfo {
    /// Port of `Package.release`.
    pub fn release(&mut self) {
        if let Some(dir) = self.workdir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// One depot in the plan.
#[derive(Clone, Debug, Default)]
pub struct DepotInfo {
    pub depot_id: i64,
    pub manifest_id: i64,
    pub role: String,
    pub os_match: bool,
    pub os_evidence: String,
    pub reason: String,
    pub superseded: bool,
    pub key_origin: String,
    pub key_state: String,
    pub sidecar: Option<PathBuf>,
    pub size_on_disk: i64,
    pub filenames_encrypted: bool,
    pub skipped: bool,
    pub skipped_reason: String,
}

impl DepotInfo {
    /// `DepotPlan.fetchable`.
    pub fn fetchable(&self) -> bool {
        !self.skipped && self.manifest_id > 0
    }
}

/// The plan fields the fetch orchestration reads.
#[derive(Clone, Debug, Default)]
pub struct PlanView {
    pub appid: i64,
    pub name: String,
    pub source: String,
    pub installdir: String,
    pub os_target: String,
    pub branch: String,
    pub total_size: i64,
    pub depots: Vec<DepotInfo>,
    pub fetchable: Vec<i64>,
    pub blocked: Vec<i64>,
    pub suspect: Vec<i64>,
    /// Per-depot tokens the lua carries; handed to the downloader as `-apptoken`.
    pub tokens: BTreeMap<i64, String>,
    pub notes: Vec<String>,
}

/// `Package.to_dict` for the emit payload.
pub fn package_to_dict(package: &PackageInfo) -> Value {
    let path_text = |p: &Option<PathBuf>| -> String {
        p.as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let manifests: Map<String, Value> = package
        .manifests
        .iter()
        .map(|(d, p)| {
            (
                d.to_string(),
                Value::String(p.to_string_lossy().into_owned()),
            )
        })
        .collect();
    let depot_manifests: Map<String, Value> = package
        .depot_manifests
        .iter()
        .map(|(d, m)| (d.to_string(), json!(m)))
        .collect();
    json!({
        "appid": package.appid,
        "name": package.name,
        "source": package.source,
        "lua": path_text(&package.lua),
        "manifests": manifests,
        "depot_manifests": depot_manifests,
        "keys_file": path_text(&package.keys_file),
        "notes": package.notes,
        "warnings": package.warnings,
    })
}

/// `DepotPlan.to_dict`.
fn depot_to_dict(row: &DepotInfo) -> Value {
    json!({
        "depot": row.depot_id,
        "manifest": row.manifest_id,
        "role": row.role,
        "os_match": row.os_match,
        "os_evidence": row.os_evidence,
        "reason": row.reason,
        "superseded": row.superseded,
        "key_origin": row.key_origin,
        "key_state": row.key_state,
        "size_on_disk": row.size_on_disk,
        "filenames_encrypted": row.filenames_encrypted,
        "skipped": row.skipped,
        "skipped_reason": row.skipped_reason,
        "sidecar": row.sidecar.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        "fetchable": row.fetchable(),
    })
}

/// `Plan.to_dict` for `plan --json` and the dry-run emit payload.
pub fn plan_to_dict(plan: &PlanView) -> Value {
    let tokens: Map<String, Value> = plan
        .tokens
        .iter()
        .map(|(d, t)| (d.to_string(), Value::String(t.clone())))
        .collect();
    json!({
        "appid": plan.appid,
        "name": plan.name,
        "source": plan.source,
        "installdir": plan.installdir,
        "os": plan.os_target,
        "branch": plan.branch,
        "depots": plan.depots.iter().map(depot_to_dict).collect::<Vec<_>>(),
        "fetchable": plan.fetchable,
        "blocked": plan.blocked,
        "suspect": plan.suspect,
        "total_size": plan.total_size,
        "tokens": tokens,
        "notes": plan.notes,
    })
}

/// Key resolution as the orchestration needs it.
#[derive(Clone, Debug, Default)]
pub struct KeyView {
    pub keys: BTreeMap<i64, String>,
    pub origins: BTreeMap<i64, String>,
}

impl KeyView {
    pub fn usable(&self, depot_id: i64) -> bool {
        self.keys.get(&depot_id).is_some_and(|key| !key.is_empty())
    }
    pub fn state(&self, depot_id: i64) -> String {
        self.origins
            .get(&depot_id)
            .cloned()
            .unwrap_or_else(|| "no key".to_string())
    }
}

/// One depot handed to DepotDownloaderMod.
#[derive(Clone, Debug, Default)]
pub struct DepotRequest {
    pub depot_id: i64,
    pub manifest_id: i64,
    pub role: String,
    pub appid: i64,
    pub target: PathBuf,
    pub manifest_file: PathBuf,
    pub keys_file: Option<PathBuf>,
    pub key_hex: String,
    pub options: Options,
    pub out_root: PathBuf,
    pub token: String,
}

/// What DepotDownloaderMod reported for one depot.
#[derive(Clone, Debug, Default)]
pub struct DepotReport {
    pub depot: i64,
    pub manifest: i64,
    pub role: String,
    pub ok: bool,
    pub files: i64,
    pub bytes: i64,
    pub seconds: f64,
    pub transferred: i64,
    pub refused: String,
    pub code: i32,
    pub cancelled: bool,
    pub attempts: i64,
    pub built: String,
    pub why: String,
    pub fatal: bool,
    pub stuck: bool,
    pub raised: bool,
    pub manifest_source: String,
}

impl DepotReport {
    pub fn to_value(&self) -> Value {
        json!({
            "depot": self.depot,
            "manifest": self.manifest,
            "role": self.role,
            "ok": self.ok,
            "files": self.files,
            "bytes": self.bytes,
            "seconds": self.seconds,
            "transferred": self.transferred,
            "refused": self.refused,
            "code": self.code,
            "cancelled": self.cancelled,
            "attempts": self.attempts,
            "built": self.built,
            "why": self.why,
            "fatal": self.fatal,
            "stuck": self.stuck,
            "raised": self.raised,
            "source": self.manifest_source,
        })
    }
}

/// A census of a depot's files on disk.
#[derive(Clone, Debug, Default)]
pub struct Census {
    pub expected: i64,
    pub files: i64,
    pub bytes: i64,
    pub missing: Vec<String>,
}

/// The services the orchestration needs from the other Rust ports.
pub trait FetchHost {
    fn fetch_package(&mut self, appid: i64, options: &Options) -> Result<PackageInfo, String>;
    fn app_info(&mut self, appid: i64) -> Result<Option<Value>, String>;
    fn build_plan(
        &mut self,
        package: &PackageInfo,
        options: &Options,
        app_info: Option<&Value>,
    ) -> Result<PlanView, String>;
    fn ensure_entitlement(
        &mut self,
        package: &PackageInfo,
        options: &Options,
    ) -> Result<String, String>;
    fn resolve_keys(
        &mut self,
        package: &PackageInfo,
        plan: &PlanView,
        options: &Options,
    ) -> Result<KeyView, String>;
    fn attach_flag_key(&mut self, keys: &mut KeyView, options: &Options, plan: &PlanView);
    fn run_depot(&mut self, request: &DepotRequest) -> DepotReport;
    fn tally(
        &mut self,
        depot_id: i64,
        manifest_id: i64,
        key_hex: &str,
        target: &Path,
        out: &Path,
    ) -> Census;
    fn checkpoint_completed(
        &mut self,
        out: &Path,
        appid: i64,
        depot_id: i64,
        manifest_id: i64,
    ) -> Option<String>;
    fn checkpoint_mark(
        &mut self,
        out: &Path,
        appid: i64,
        depot_id: i64,
        manifest_id: i64,
        dest: &Path,
        files: i64,
        bytes: i64,
        built: &str,
    );
    fn write_record(
        &mut self,
        appid: i64,
        outcome: &Outcome,
        plan: &PlanView,
        keys: &KeyView,
        options: &Options,
        fetched: &BTreeMap<i64, DepotReport>,
    );
    fn write_library_entry(
        &mut self,
        plan: &PlanView,
        target: &Path,
        options: &Options,
    ) -> Result<String, String>;
    fn probe_depotdownloader(&mut self) -> Vec<String>;
}

/// Store lookup helpers for `resolve_appid`: the same endpoints and parse rules
/// as `steamapi.resolve`, kept local so `fetch-rs` does not pull another crate
/// into its size budget.
const STORE: &str = "https://store.steampowered.com";
const STORE_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0 Safari/537.36";

struct StoreAppInfo {
    appid: i64,
    name: String,
    kind: String,
}

impl StoreAppInfo {
    fn is_game(&self) -> bool {
        self.kind.is_empty() || self.kind == "game"
    }
}

/// Python `urllib.parse.quote_plus`: spaces become `+`, `_.-~` stay as they are.
fn store_encode(text: &str) -> String {
    let mut out = String::new();
    for &byte in text.as_bytes() {
        if byte == b' ' {
            out.push('+');
        } else if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn store_get_text(url: &str) -> Option<String> {
    use std::time::Duration;
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .proxy(ureq::Proxy::try_from_env())
        .tls_config(tls)
        .build();
    let client: ureq::Agent = config.into();
    let mut response = client
        .get(url)
        .header("User-Agent", STORE_USER_AGENT)
        .header("Accept", "application/json,text/html")
        .call()
        .ok()?;
    if !(200..300).contains(&response.status().as_u16()) {
        return None;
    }
    let bytes = response.body_mut().read_to_vec().ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn store_get_json(url: &str) -> Option<Value> {
    let body = store_get_text(url)?;
    if body.is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(&body) {
        Ok(Value::Object(map)) => Some(Value::Object(map)),
        Ok(_) => None,
        Err(_) => {
            log_note("store answered with something that is not JSON");
            None
        }
    }
}

fn store_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

fn store_str(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// The `success` entry out of an `appdetails` response. Steam sometimes answers
/// under another key, with the real id in `steam_appid`.
fn store_entry_for(data: &Value, appid: i64) -> Option<Value> {
    let Value::Object(map) = data else {
        return None;
    };
    if let Some(entry) = map.get(&appid.to_string())
        && let Value::Object(fields) = entry
        && store_truthy(fields.get("success"))
    {
        return Some(entry.clone());
    }
    map.values()
        .find(|entry| {
            let Value::Object(fields) = entry else {
                return false;
            };
            store_truthy(fields.get("success"))
        })
        .cloned()
}

fn store_app_from(data: &Value, appid: i64) -> Option<StoreAppInfo> {
    let entry = store_entry_for(data, appid)?;
    let Value::Object(fields) = &entry else {
        return None;
    };
    let Some(Value::Object(body)) = fields.get("data") else {
        return None;
    };
    let resolved = match body.get("steam_appid") {
        Some(value) if store_truthy(Some(value)) => {
            let raw = store_str(Some(value));
            raw.parse::<i64>().unwrap_or(appid)
        }
        _ => appid,
    };
    Some(StoreAppInfo {
        appid: resolved,
        name: store_str(body.get("name")),
        kind: store_str(body.get("type")),
    })
}

fn store_app_details(appid: i64) -> Option<StoreAppInfo> {
    let url = format!("{STORE}/api/appdetails?appids={appid}&filters=basic,price_overview");
    let data = store_get_json(&url).unwrap_or_else(|| json!({}));
    store_app_from(&data, appid)
}

fn store_as_game(appid: i64, fallback_name: &str) -> Option<StoreAppInfo> {
    let mut info = store_app_details(appid)?;
    if !info.is_game() {
        return None;
    }
    if info.name.is_empty() && !fallback_name.is_empty() {
        info.name = fallback_name.to_string();
    }
    Some(info)
}

fn store_from_search(query: &str, limit: i64) -> Vec<StoreAppInfo> {
    let encoded = format!("term={}&l=en&cc=US", store_encode(query));
    let url = format!("{STORE}/api/storesearch/?{encoded}");
    let Some(Value::Object(data)) = store_get_json(&url) else {
        return Vec::new();
    };
    let items = data
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut results = Vec::new();
    for entry in items.iter().take((limit.max(0) as usize).saturating_mul(3)) {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let raw_id = object.get("id");
        if !store_truthy(raw_id) {
            continue;
        }
        let text = store_str(raw_id);
        if text.is_empty() || !text.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let Ok(number) = text.parse::<i64>() else {
            continue;
        };
        let fallback = store_str(object.get("name"));
        if let Some(found) = store_as_game(number, &fallback) {
            results.push(found);
        }
        if results.len() as i64 >= limit {
            break;
        }
    }
    results
}

fn store_scan_markup(body: &str, prefix: &str, quote: bool) -> Vec<i64> {
    let bytes = body.as_bytes();
    let mut found = Vec::new();
    let mut cursor = 0usize;
    while let Some(offset) = body.get(cursor..).and_then(|rest| rest.find(prefix)) {
        let start = cursor + offset + prefix.len();
        let mut end = start;
        while let Some(byte) = bytes.get(end)
            && byte.is_ascii_digit()
        {
            end += 1;
        }
        let closed = !quote || bytes.get(end).copied() == Some(b'"');
        if end > start && closed {
            let digits = body.get(start..end).unwrap_or("");
            if let Ok(number) = digits.parse::<i64>()
                && !found.contains(&number)
            {
                found.push(number);
            }
            cursor = end + usize::from(quote);
        } else {
            cursor = cursor + offset + 1;
        }
    }
    found
}

fn store_appids_from_markup(body: &str) -> Vec<i64> {
    let found = store_scan_markup(body, "data-ds-appid=\"", true);
    if !found.is_empty() {
        return found;
    }
    store_scan_markup(body, "/app/", false)
}

fn store_from_suggest_markup(query: &str, limit: i64) -> Vec<StoreAppInfo> {
    let encoded = format!("term={}&f=games&cc=US&l=en", store_encode(query));
    let url = format!("{STORE}/search/suggest?{encoded}");
    let Some(body) = store_get_text(&url) else {
        return Vec::new();
    };
    if body.is_empty() {
        return Vec::new();
    }
    let cap = (limit.max(0) as usize).saturating_mul(3);
    let mut candidates: Vec<i64> = Vec::new();
    let first = body.trim_start().chars().next();
    if (first.is_none() || matches!(first, Some('{') | Some('[')))
        && let Ok(Value::Object(data)) = serde_json::from_str::<Value>(&body)
        && let Some(Value::Array(ids)) = data.get("ids")
    {
        for entry in ids.iter().take(cap) {
            let Some(object) = entry.as_object() else {
                continue;
            };
            let raw = object.get("id");
            if !store_truthy(raw) {
                continue;
            }
            let text = store_str(raw);
            if !text.is_empty()
                && text.chars().all(|ch| ch.is_ascii_digit())
                && let Ok(number) = text.parse::<i64>()
            {
                candidates.push(number);
            }
        }
    }
    if candidates.is_empty() {
        candidates = store_appids_from_markup(&body)
            .into_iter()
            .take(cap)
            .collect();
    }
    let mut results = Vec::new();
    for appid in candidates {
        if let Some(found) = store_as_game(appid, "") {
            results.push(found);
        }
        if results.len() as i64 >= limit {
            break;
        }
    }
    results
}

fn store_search(query: &str, limit: i64) -> Vec<StoreAppInfo> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let results = store_from_search(query, limit);
    if !results.is_empty() {
        return results;
    }
    log_note("store search returned nothing usable; trying the suggest endpoint");
    store_from_suggest_markup(query, limit)
}

fn store_resolve(query: &str) -> Option<StoreAppInfo> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    if !query.is_empty()
        && query.chars().all(|ch| ch.is_ascii_digit())
        && let Ok(appid) = query.parse::<i64>()
    {
        match store_app_details(appid) {
            Some(info) if info.is_game() => return Some(info),
            Some(info) => {
                let kind = if info.kind.is_empty() {
                    "unknown"
                } else {
                    info.kind.as_str()
                };
                log_warn(&format!("app id {query} is a {kind} entry, not a game"));
            }
            None => log_warn(&format!("app id {query} is not on the store")),
        }
    }
    let candidates = store_search(query, 8);
    if candidates.is_empty() {
        return None;
    }
    for candidate in &candidates {
        if !candidate.name.is_empty() && candidate.name.to_lowercase() == query.to_lowercase() {
            return Some(StoreAppInfo {
                appid: candidate.appid,
                name: candidate.name.clone(),
                kind: candidate.kind.clone(),
            });
        }
    }
    let candidate = candidates.first()?;
    Some(StoreAppInfo {
        appid: candidate.appid,
        name: candidate.name.clone(),
        kind: candidate.kind.clone(),
    })
}

/// Port of `resolve_appid` (`fetch.py:187`), with the store lookup for a name.
pub fn resolve_appid(text: &str) -> Result<i64, String> {
    let trimmed = text.trim();
    if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
        return trimmed
            .parse::<i64>()
            .map_err(|_| format!("ValueError: invalid literal for int(): {trimmed}"));
    }
    if let Some(found) = store_resolve(trimmed) {
        log_note(&format!(
            "{} is app {} ({})",
            py_repr_str(trimmed),
            found.appid,
            found.name
        ));
        return Ok(found.appid);
    }
    Err(format!(
        "SystemExit: could not turn {} into an app id; Steam's store did not know it",
        py_repr_str(trimmed)
    ))
}

fn spec_is_local(spec: &str) -> bool {
    spec.starts_with('.')
        || spec.starts_with('/')
        || spec.starts_with("C:")
        || spec.starts_with('~')
        || spec.ends_with(".zip")
        || spec.ends_with(".lua")
        || spec.ends_with(".manifest")
}

/// Port of `fetch_package` / `_fetch_package` (`fetch.py:206`).
pub fn fetch_package(
    appid: i64,
    options: &Options,
    host: &mut dyn FetchHost,
) -> Result<PackageInfo, String> {
    let spec = options.provider.clone();
    if spec_is_local(&spec) {
        let package = host.fetch_package(appid, options)?;
        if package.appid != appid && package.lua.is_none() && package.manifests.is_empty() {
            return Err(format!(
                "SystemExit: {spec} holds nothing usable for app {appid}. It needs a <appid>.lua, or a <depot>_<manifest>.manifest named for a build of this app. `zaku describe <path>` reads either one without downloading anything, and says which app it thinks it is."
            ));
        }
        for warning in &package.warnings {
            log_warn(&format!("{spec}: {warning}"));
        }
        return Ok(package);
    }
    let package = host.fetch_package(appid, options)?;
    if package.lua.is_none() && package.manifests.is_empty() {
        return Err(format!(
            "SystemExit: did not return a package for {appid}. A local directory works too: --provider ./path/to/package"
        ));
    }
    for warning in &package.warnings {
        log_warn(&format!("{spec}: {warning}"));
    }
    Ok(package)
}

fn try_entitlement(package: &PackageInfo, options: &Options, host: &mut dyn FetchHost) -> String {
    if options.entitlement_mode == "off" {
        return "skipped (--entitlement off)".to_string();
    }
    host.ensure_entitlement(package, options)
        .unwrap_or_else(|why| why)
}

/// A safe single path component, like `zakuro_cli.safe_component`.
fn safe_component(name: &str, fallback: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.chars().any(|c| {
            (c as u32) < 0x20
                || c == '"'
                || c == '*'
                || c == '?'
                || c == '<'
                || c == '>'
                || c == '|'
        })
    {
        return fallback.to_string();
    }
    trimmed.to_string()
}

/// Where this game's files go: `<out>/<installdir>`, sanitised twice.
fn destination(root: &Path, plan: &PlanView) -> PathBuf {
    let folder = safe_component(&plan.installdir, &format!("app_{}", plan.appid));
    root.join(folder)
}

fn stopped(cancel: Option<&dyn Fn() -> bool>) -> bool {
    if let Some(cancel) = cancel
        && cancel()
    {
        return true;
    }
    false
}

/// Port of `_drop_downloader_state` (`fetch.py:1120`).
pub fn drop_downloader_state(target: &Path) -> bool {
    let path = target.join(".DepotDownloader");
    if !path.is_dir() {
        return false;
    }
    if let Err(err) = std::fs::remove_dir_all(&path) {
        log_warn(&format!("could not remove {}: {err}", path.display()));
        return false;
    }
    log_note(&format!(
        "removed {}: the download finished, so the downloader's resume state is not needed",
        path.display()
    ));
    true
}

/// Port of `_work_dir` (`fetch.py:1078`).
fn work_dir(out: &Path, parts: &[&str]) -> PathBuf {
    let mut path = out.to_path_buf();
    path.push(".zaku");
    for part in parts {
        path.push(part);
    }
    path
}

fn timestamp() -> String {
    // Local time is not needed for the log file's uniqueness here; the caller
    // supplies a clock seed if it needs one. Use seconds since the epoch.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    secs.to_string()
}

/// Port of `run_log` (`fetch.py:1138`).
pub fn run_log(out: &Path, appid: i64) -> Option<PathBuf> {
    let target = work_dir(out, &["logs", &format!("{appid}-{}.jsonl", timestamp())]);
    if let Some(parent) = target.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        log_warn(&format!(
            "could not open a run log at {}: {err}",
            target.display()
        ));
        return None;
    }
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&target)
    {
        Ok(_) => Some(target),
        Err(err) => {
            log_warn(&format!(
                "could not open a run log at {}: {err}",
                target.display()
            ));
            None
        }
    }
}

/// Port of `log_event` (`fetch.py:1165`).
pub fn log_event(path: Option<&Path>, event: &Value) {
    let Some(path) = path else {
        return;
    };
    let line = match serde_json::to_string(event) {
        Ok(text) => text,
        Err(err) => {
            log_warn(&format!("could not write to the run log: {err}"));
            return;
        }
    };
    if let Err(err) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| {
            use std::io::Write;
            writeln!(file, "{line}")
        })
    {
        log_warn(&format!("could not write to the run log: {err}"));
    }
}

/// Port of `env_connections` (`fetch.py:1042`).
pub fn env_connections() -> i64 {
    let raw = std::env::var("ZY_CONNECTIONS").unwrap_or_default();
    let trimmed = raw.trim();
    if !trimmed.is_empty()
        && trimmed.chars().all(|c| c.is_ascii_digit())
        && let Ok(value) = trimmed.parse::<i64>()
        && value > 0
    {
        return value;
    }
    0
}

/// Port of `free_bytes` (`fetch.py:1031`): free space on the volume holding
/// `path`, found by walking up to the first existing ancestor.
pub fn free_bytes(path: &Path) -> Option<u64> {
    let mut probe = path.to_path_buf();
    while !probe.exists() && probe.parent() != Some(probe.as_path()) {
        let parent = probe.parent()?.to_path_buf();
        if parent == probe {
            break;
        }
        probe = parent;
    }
    volume_free(&probe)
}

#[cfg(windows)]
fn volume_free(path: &Path) -> Option<u64> {
    // `GetDiskFreeSpaceExW` through the Win32 API is a library call, which gate's
    // `runtime` check would flag as loading code; the orchestration reports the
    // absence rather than loading a library at run time.
    let _ = path;
    None
}

#[cfg(not(windows))]
fn volume_free(_path: &Path) -> Option<u64> {
    None
}

fn manifest_for(
    row: &DepotInfo,
    out: &Path,
    source: &str,
    app_id: i64,
) -> Result<(Option<PathBuf>, String), String> {
    if let Some(sidecar) = &row.sidecar
        && sidecar.is_file()
    {
        let name = sidecar
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Ok((Some(sidecar.clone()), format!("package {name}")));
    }
    let (raw, where_) = fetch_bytes(
        row.depot_id,
        row.manifest_id,
        &out.to_string_lossy(),
        source,
        app_id,
    )?;
    if raw.is_none() {
        return Ok((None, String::new()));
    }
    let target = manifest_file(&out.to_string_lossy(), row.depot_id, row.manifest_id);
    Ok((Some(target), where_))
}

fn write_keys(
    out_root: &Path,
    plan: &PlanView,
    keys: &KeyView,
    options: &Options,
) -> Option<PathBuf> {
    let mut lines = Vec::new();
    for row in &plan.depots {
        if row.skipped {
            continue;
        }
        if !keys.usable(row.depot_id) && !options.allow_suspect {
            continue;
        }
        let key = keys
            .keys
            .get(&row.depot_id)
            .map(String::as_str)
            .unwrap_or("");
        if !key.is_empty() {
            lines.push(format!("{};{key}", row.depot_id));
        }
    }
    if lines.is_empty() {
        return None;
    }
    let secret = work_dir(out_root, &["keys", &format!("keys-{}.txt", plan.appid)]);
    if let Some(parent) = secret.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        log_warn(&format!("could not write a depotkeys file: {err}"));
        return None;
    }
    match std::fs::write(&secret, lines.join("\n") + "\n") {
        Ok(()) => Some(secret),
        Err(err) => {
            log_warn(&format!("could not write a depotkeys file: {err}"));
            None
        }
    }
}

/// A retry reason for one depot report; empty when a second attempt cannot help.
pub fn retry_reason(report: &DepotReport) -> String {
    if report.ok || report.cancelled || report.fatal {
        return String::new();
    }
    if report.stuck {
        return if report.why.is_empty() {
            "the downloader stalled".to_string()
        } else {
            report.why.clone()
        };
    }
    if report.raised {
        return if report.why.is_empty() {
            "the downloader could not be run".to_string()
        } else {
            report.why.clone()
        };
    }
    if report.why.starts_with("depotdownloader.UNRECOGNISED") {
        return report.why.clone();
    }
    String::new()
}

const RETRY_ATTEMPTS: usize = 3;

/// Port of `_run_depot` (`fetch.py:1634`): one depot, retried while a retry can help.
fn run_depot_with_retries(
    row: &DepotInfo,
    plan: &PlanView,
    target: &Path,
    manifest_file: &Path,
    keys_file: Option<&Path>,
    key_hex: &str,
    options: &Options,
    out_root: &Path,
    host: &mut dyn FetchHost,
    cancel: Option<&dyn Fn() -> bool>,
) -> DepotReport {
    let mut report = DepotReport::default();
    let mut attempt = 0usize;
    for round in 1..=RETRY_ATTEMPTS {
        attempt = round;
        let request = DepotRequest {
            depot_id: row.depot_id,
            manifest_id: row.manifest_id,
            role: row.role.clone(),
            appid: plan.appid,
            target: target.to_path_buf(),
            manifest_file: manifest_file.to_path_buf(),
            keys_file: keys_file.map(Path::to_path_buf),
            key_hex: key_hex.to_string(),
            options: options.clone(),
            out_root: out_root.to_path_buf(),
            token: plan.tokens.get(&row.depot_id).cloned().unwrap_or_default(),
        };
        report = host.run_depot(&request);
        report.attempts = round as i64;
        if round >= RETRY_ATTEMPTS {
            break;
        }
        let reason = retry_reason(&report);
        if reason.is_empty() {
            break;
        }
        let wait = (round as f64) * 2.0;
        log_warn(&format!(
            "depot {}: {reason} -- trying again in {wait:.0}s (attempt {} of {RETRY_ATTEMPTS})",
            report.depot,
            round + 1
        ));
        if !wait_between_attempts(wait, cancel) {
            break;
        }
    }
    report.attempts = attempt as i64;
    report
}

fn wait_between_attempts(seconds: f64, cancel: Option<&dyn Fn() -> bool>) -> bool {
    let mut waited = 0.0;
    while waited < seconds {
        if let Some(cancel) = cancel
            && cancel()
        {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
        waited += 0.25;
    }
    true
}

fn emit_value(emit: &mut Option<&mut dyn FnMut(Value)>, value: Value) {
    if let Some(callback) = emit.as_mut() {
        callback(value);
    }
}

fn outcome_summary(outcomes: &[Outcome]) -> i64 {
    let any_ok = outcomes.iter().any(|o| o.ok);
    let all_ok = outcomes.iter().all(|o| o.ok);
    if any_ok && all_ok {
        return OK;
    }
    let failed = |o: &Outcome| {
        !o.error.is_empty()
            || o.depots_failed
                .iter()
                .any(|d| !d.get("cancelled").and_then(Value::as_bool).unwrap_or(false))
    };
    if outcomes.iter().any(|o| o.cancelled) && !outcomes.iter().any(failed) {
        return STOPPED;
    }
    let any_blocked = outcomes.iter().any(|o| !o.depots_blocked.is_empty());
    let any_failed = outcomes.iter().any(|o| !o.depots_failed.is_empty());
    if any_blocked && any_failed {
        return FAILED;
    }
    if any_blocked {
        return NO_KEY;
    }
    if outcomes.iter().any(failed) {
        return FAILED;
    }
    NOTHING_FETCHABLE
}

/// Port of `run_one` (`fetch.py:571`). Never raises; the outcome carries the reason.
pub fn run_one(
    appid: i64,
    options: &Options,
    host: &mut dyn FetchHost,
    emit: &mut Option<&mut dyn FnMut(Value)>,
    cancel: Option<&dyn Fn() -> bool>,
) -> Outcome {
    let mut outcome = Outcome {
        appid,
        ..Outcome::default()
    };
    let mut package = match fetch_package(appid, options, host) {
        Ok(package) => package,
        Err(error) => {
            outcome.error = error;
            return outcome;
        }
    };
    let mut app_info: Option<Value> = None;
    if options.use_app_info {
        match host.app_info(appid) {
            Ok(info) => app_info = info,
            Err(exc) => log_note(&format!(
                "no app info for {appid} ({exc}); planning from the package alone, so platform filtering is guesswork"
            )),
        }
    } else {
        log_note(&format!(
            "no app info for {appid}: not asked for; pass --app-info to use it. Planning from the package alone, so platform filtering falls back to depot names."
        ));
    }

    let mut plan = match host.build_plan(&package, options, app_info.as_ref()) {
        Ok(plan) => plan,
        Err(error) => {
            outcome.error = error;
            package.release();
            return outcome;
        }
    };
    outcome.name = plan.name.clone();
    outcome.dest = destination(Path::new(&options.out), &plan)
        .to_string_lossy()
        .into_owned();
    outcome.package_source = package.source.clone();

    let limit = options.thread_limit();
    if limit > 0 {
        let named = if options.max_threads > 0 {
            "--max-threads"
        } else {
            "--connections"
        };
        outcome.note = format!("{limit} concurrent download(s), from {named}");
        log_note(&format!(
            "concurrency: {limit} (-max-downloads, from {named})"
        ));
    }

    if options.dry_run {
        outcome.ok = true;
        outcome.note = [outcome.note.as_str(), "dry run; nothing was downloaded"]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        outcome.depots_blocked = plan.blocked.clone();
        outcome.depots_suspect = plan.suspect.clone();
        outcome.would_fetch = plan.fetchable.clone();
        emit_value(
            emit,
            json!({
                "kind": "plan",
                "package": package_to_dict(&package),
                "plan": plan_to_dict(&plan),
                "outcome": outcome.to_dict(),
            }),
        );
        package.release();
        return outcome;
    }

    if !plan.blocked.is_empty() {
        let blocked = plan.blocked.clone();
        log_warn(&format!(
            "{} depot(s) have a manifest but no usable key: {}",
            blocked.len(),
            blocked
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
        let why = try_entitlement(&package, options, host);
        log_note(&format!("entitlement: {why}"));
        outcome.note = why.clone();
        if why.contains("already keyed")
            && let Ok(rebuilt) = host.build_plan(&package, options, app_info.as_ref())
        {
            plan = rebuilt;
        }
    }
    outcome.depots_blocked = plan.blocked.clone();
    outcome.depots_suspect = plan.suspect.clone();

    let mut keys = match host.resolve_keys(&package, &plan, options) {
        Ok(keys) => keys,
        Err(error) => {
            outcome.error = error;
            package.release();
            return outcome;
        }
    };
    host.attach_flag_key(&mut keys, options, &plan);

    let target = destination(Path::new(&options.out), &plan);
    if let Err(err) = std::fs::create_dir_all(&target) {
        outcome.error = format!("could not create {}: {err}", target.display());
        emit_value(
            emit,
            json!({"kind": "result", "outcome": outcome.to_dict()}),
        );
        package.release();
        return outcome;
    }

    log_rule(&format!("downloading into {}", target.display()));
    let journal = if options.log_run {
        run_log(Path::new(&options.out), appid)
    } else {
        None
    };
    if let Some(path) = &journal {
        outcome.run_log = path.to_string_lossy().into_owned();
    }
    log_event(
        journal.as_deref(),
        &json!({
            "at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0),
            "event": "start",
            "appid": appid,
            "name": plan.name,
            "dest": target.to_string_lossy(),
            "package": package.source,
        }),
    );

    let wanted: Vec<&DepotInfo> = plan
        .depots
        .iter()
        .filter(|row| !row.skipped && keys.usable(row.depot_id))
        .collect();
    let keys_file = if wanted.is_empty() {
        None
    } else {
        write_keys(Path::new(&options.out), &plan, &keys, options)
    };

    let mut fetched: BTreeMap<i64, DepotReport> = BTreeMap::new();
    let mut downloaded = 0i64;
    for row in &plan.depots {
        if row.skipped {
            log_note(&format!(
                "depot {}: skipped, {}",
                row.depot_id, row.skipped_reason
            ));
            log_event(
                journal.as_deref(),
                &json!({"at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0), "event": "skipped", "depot": row.depot_id, "why": row.skipped_reason}),
            );
            continue;
        }
        if stopped(cancel) {
            outcome.cancelled = true;
            outcome.note = outcome
                .note
                .trim_matches(|c| c == ';' || c == ' ')
                .to_string();
            outcome.note = format!("{}; stopped", outcome.note)
                .trim_matches(|c| c == ';' || c == ' ')
                .to_string();
            log_event(
                journal.as_deref(),
                &json!({"at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0), "event": "stopped"}),
            );
            break;
        }
        if !keys.usable(row.depot_id) {
            log_warn(&format!(
                "depot {}: no usable key ({}); not downloaded",
                row.depot_id,
                keys.state(row.depot_id)
            ));
            log_event(
                journal.as_deref(),
                &json!({"at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0), "event": "no_key", "depot": row.depot_id, "state": keys.state(row.depot_id)}),
            );
            continue;
        }
        let (manifest_file, manifest_source) = match manifest_for(
            row,
            Path::new(&options.out),
            &options.manifest_source,
            appid,
        ) {
            Ok((Some(path), source)) => (path, source),
            Ok((None, _)) => {
                let why = format!(
                    "depot {}: no manifest for build {} from the package or the mirror",
                    row.depot_id, row.manifest_id
                );
                log_warn(&why);
                outcome
                    .depots_failed
                    .push(json!({"depot": row.depot_id, "why": why}));
                log_event(
                    journal.as_deref(),
                    &json!({"at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0), "event": "no_manifest", "depot": row.depot_id, "manifest": row.manifest_id}),
                );
                if !options.keep_going {
                    outcome.error = why;
                    break;
                }
                continue;
            }
            Err(error) => {
                outcome.error = error;
                break;
            }
        };

        if !options.validate
            && let Some(built) = host.checkpoint_completed(
                Path::new(&options.out),
                appid,
                row.depot_id,
                row.manifest_id,
            )
        {
            let key_hex = keys.keys.get(&row.depot_id).cloned().unwrap_or_default();
            let census = host.tally(
                row.depot_id,
                row.manifest_id,
                &key_hex,
                &target,
                Path::new(&options.out),
            );
            if census.expected > 0 && census.files == census.expected {
                outcome.depots_ok.push(row.depot_id);
                outcome.files += census.files;
                outcome.bytes_on_disk += census.bytes;
                fetched.insert(
                    row.depot_id,
                    DepotReport {
                        depot: row.depot_id,
                        manifest: row.manifest_id,
                        role: row.role.clone(),
                        ok: true,
                        files: census.files,
                        bytes: census.bytes,
                        built: built.clone(),
                        manifest_source: manifest_source.clone(),
                        ..DepotReport::default()
                    },
                );
                log_note(&format!(
                    "depot {}: already complete at manifest {} ({} files, {}); not fetched",
                    row.depot_id,
                    row.manifest_id,
                    census.files,
                    human(census.bytes).unwrap_or_default()
                ));
                log_event(
                    journal.as_deref(),
                    &json!({"at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0), "event": "already_done", "depot": row.depot_id, "manifest": row.manifest_id}),
                );
                continue;
            }
        }

        let origin = keys
            .origins
            .get(&row.depot_id)
            .cloned()
            .unwrap_or_else(|| "unknown".to_string());
        log_note(&format!(
            "depot {} manifest {} [{}] key from {origin}; manifest from {manifest_source}",
            row.depot_id, row.manifest_id, row.role
        ));
        log_event(
            journal.as_deref(),
            &json!({"at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0), "event": "depot_start", "depot": row.depot_id, "manifest": row.manifest_id, "role": row.role, "key_origin": origin, "manifest_source": manifest_source}),
        );

        let key_hex = keys.keys.get(&row.depot_id).cloned().unwrap_or_default();
        let mut result = run_depot_with_retries(
            row,
            &plan,
            &target,
            &manifest_file,
            keys_file.as_deref(),
            &key_hex,
            options,
            Path::new(&options.out),
            host,
            cancel,
        );
        result.manifest_source = manifest_source.clone();
        downloaded += 1;
        outcome.files += result.files;
        outcome.bytes_on_disk += result.bytes;
        log_event(journal.as_deref(), &{
            let mut event = result.to_value();
            if let Some(map) = event.as_object_mut() {
                map.insert("event".to_string(), Value::String("depot_done".to_string()));
                map.insert(
                    "at".to_string(),
                    json!(
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs_f64())
                            .unwrap_or(0.0)
                    ),
                );
            }
            event
        });
        if result.ok {
            outcome.depots_ok.push(row.depot_id);
            host.checkpoint_mark(
                Path::new(&options.out),
                appid,
                row.depot_id,
                row.manifest_id,
                &target,
                result.files,
                result.bytes,
                &result.built,
            );
            log_note(&format!(
                "depot {}: {} files, {} in {:.1}s",
                row.depot_id,
                result.files,
                human(result.bytes).unwrap_or_default(),
                result.seconds
            ));
            fetched.insert(row.depot_id, result);
            continue;
        }
        let why = result.why.clone();
        let stopped_here = result.cancelled;
        let entry = if stopped_here {
            outcome.cancelled = true;
            json!({"depot": row.depot_id, "why": why, "cancelled": true})
        } else {
            json!({"depot": row.depot_id, "why": why})
        };
        outcome.depots_failed.push(entry);
        log_warn(&format!("depot {}: {why}", row.depot_id));
        if !options.keep_going {
            if !stopped_here {
                outcome.error = why;
            }
            break;
        }
    }

    outcome.ok = outcome.depots_failed.is_empty()
        && outcome.depots_blocked.is_empty()
        && !outcome.depots_ok.is_empty();
    if outcome.error.is_empty()
        && outcome
            .depots_failed
            .iter()
            .any(|d| !d.get("cancelled").and_then(Value::as_bool).unwrap_or(false))
    {
        outcome.error = format!("{} depot(s) failed", outcome.depots_failed.len());
    }

    if outcome.ok {
        outcome.downloader_state_removed = drop_downloader_state(&target);
    } else {
        log_note(&format!(
            "left {} in place: the run did not finish, so the next attempt may want it",
            target.join(".DepotDownloader").display()
        ));
    }

    if outcome.ok && downloaded > 0 {
        host.write_record(appid, &outcome, &plan, &keys, options, &fetched);
        log_event(
            journal.as_deref(),
            &json!({"at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0), "event": "record", "appid": appid, "dest": outcome.dest, "depots": outcome.depots_ok}),
        );
    } else if outcome.ok {
        log_note("every depot was already complete, so the build record was left as it was");
    }

    log_event(
        journal.as_deref(),
        &json!({"at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0), "event": "end", "ok": outcome.ok, "error": outcome.error, "depots_ok": outcome.depots_ok, "depots_blocked": outcome.depots_blocked, "failed": outcome.depots_failed}),
    );

    if emit.is_some() && options.emit == "library" && outcome.ok {
        match host.write_library_entry(&plan, &target, options) {
            Ok(written) => log_note(&format!("wrote {written}")),
            Err(exc) => log_warn(&format!(
                "the files are on disk but the library entry failed: {exc}"
            )),
        }
    }

    emit_value(
        emit,
        json!({
            "kind": "result",
            "package": package_to_dict(&package),
            "plan": plan_to_dict(&plan),
            "outcome": outcome.to_dict(),
        }),
    );
    package.release();
    outcome
}

/// Port of `run` (`fetch.py:949`): several apps, each failing alone.
pub fn run(
    appids: &[i64],
    options: &Options,
    host: &mut dyn FetchHost,
    emit: &mut Option<&mut dyn FnMut(Value)>,
    cancel: Option<&dyn Fn() -> bool>,
) -> (Vec<Outcome>, i64) {
    let mut outcomes = Vec::new();
    let total = appids.len();
    for (index, appid) in appids.iter().enumerate() {
        log_rule(&format!("[{}/{total}] app {appid}", index + 1));
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_one(*appid, options, host, emit, cancel)
        })) {
            Ok(outcome) => outcomes.push(outcome),
            Err(_) => {
                log_warn(&format!("app {appid}: panic while fetching"));
                outcomes.push(Outcome {
                    appid: *appid,
                    error: "panic while fetching".to_string(),
                    ..Outcome::default()
                });
            }
        }
    }
    let code = outcome_summary(&outcomes);
    (outcomes, code)
}

/// Port of `_raw_key_lines` (`fetch.py:1833`).
fn raw_key_lines(options: &Options, depots: &[(i64, i64)]) -> Vec<String> {
    let mut resolved: BTreeMap<i64, String> = BTreeMap::new();
    if !options.keys_file.is_empty()
        && let Ok(text) = std::fs::read_to_string(&options.keys_file)
    {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let pair = line
                .split_once(';')
                .or_else(|| line.split_once(':'))
                .or_else(|| line.rsplit_once(char::is_whitespace));
            if let Some((left, right)) = pair
                && let Ok(depot) = left.trim().parse::<i64>()
            {
                resolved.insert(depot, right.trim().to_string());
            }
        }
    }
    let flag = options.depotkey.trim().to_string();
    if !flag.is_empty() {
        let is_hex = flag.len() >= 64 && flag.chars().all(|c| c.is_ascii_hexdigit());
        if is_hex {
            for (depot_id, _) in depots {
                resolved.entry(*depot_id).or_insert_with(|| flag.clone());
            }
        } else {
            let mut parts = flag.splitn(2, [';', ':']);
            if let (Some(left), Some(right)) = (parts.next(), parts.next())
                && !left.trim().is_empty()
                && left.trim().chars().all(|c| c.is_ascii_digit())
                && let Ok(depot) = left.trim().parse::<i64>()
            {
                resolved.insert(depot, right.trim().to_string());
            } else {
                log_warn(&format!(
                    "--depotkey {} is neither a depot;KEY pair nor a 64-hex key; ignored",
                    py_repr_str(&flag)
                ));
            }
        }
    }
    depots
        .iter()
        .filter_map(|(depot_id, _)| {
            resolved
                .get(depot_id)
                .map(|key| format!("{depot_id};{key}"))
        })
        .collect()
}

/// Port of `run_raw` (`fetch.py:1735`): explicit `(depot, manifest)` pairs.
pub fn run_raw(
    appid: i64,
    depots: &[(i64, i64)],
    options: &Options,
    host: &mut dyn FetchHost,
    emit: &mut Option<&mut dyn FnMut(Value)>,
    cancel: Option<&dyn Fn() -> bool>,
) -> Outcome {
    let mut outcome = Outcome {
        appid,
        ..Outcome::default()
    };
    if options.dry_run {
        outcome.ok = true;
        outcome.would_fetch = depots.iter().map(|(d, _)| *d).collect();
        outcome.note = "dry run; nothing was downloaded".to_string();
        emit_value(
            emit,
            json!({
                "kind": "plan",
                "raw": depots.iter().map(|(d, m)| json!([d, m])).collect::<Vec<_>>(),
                "outcome": outcome.to_dict(),
            }),
        );
        return outcome;
    }
    let dest = PathBuf::from(&options.out);
    if let Err(err) = std::fs::create_dir_all(&dest) {
        outcome.error = format!("could not create {}: {err}", dest.display());
        emit_value(
            emit,
            json!({"kind": "result", "outcome": outcome.to_dict()}),
        );
        return outcome;
    }
    outcome.dest = dest.to_string_lossy().into_owned();

    let lines = raw_key_lines(options, depots);
    let keys_file = if lines.is_empty() {
        None
    } else {
        let secret = work_dir(&dest, &["keys", "keys-raw.txt"]);
        if let Some(parent) = secret.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            log_warn(&format!("could not write a depotkeys file: {err}"));
            None
        } else {
            match std::fs::write(&secret, lines.join("\n") + "\n") {
                Ok(()) => Some(secret),
                Err(err) => {
                    log_warn(&format!("could not write a depotkeys file: {err}"));
                    None
                }
            }
        }
    };

    let plan = PlanView {
        appid,
        ..PlanView::default()
    };
    let mut fetched: BTreeMap<i64, DepotReport> = BTreeMap::new();
    for (depot_id, manifest_id) in depots {
        if stopped(cancel) {
            outcome.cancelled = true;
            outcome.note = "stopped".to_string();
            break;
        }
        let row = DepotInfo {
            depot_id: *depot_id,
            manifest_id: *manifest_id,
            role: "raw".to_string(),
            ..DepotInfo::default()
        };
        let manifest_file = match manifest_for(&row, &dest, &options.manifest_source, appid) {
            Ok((Some(path), _)) => path,
            Ok((None, _)) => {
                let why = format!(
                    "depot {depot_id}: no manifest for build {manifest_id} from the package or the mirror"
                );
                log_warn(&why);
                outcome.depots_failed.push(
                    json!({"depot": depot_id, "manifest": manifest_id, "why": why, "refused": ""}),
                );
                if !options.keep_going {
                    outcome.error = why;
                    break;
                }
                continue;
            }
            Err(error) => {
                outcome.error = error;
                break;
            }
        };
        let result = run_depot_with_retries(
            &row,
            &plan,
            &dest,
            &manifest_file,
            keys_file.as_deref(),
            "",
            options,
            &dest,
            host,
            cancel,
        );
        outcome.files += result.files;
        outcome.bytes_on_disk += result.bytes;
        if result.ok {
            outcome.depots_ok.push(*depot_id);
            fetched.insert(*depot_id, result);
            continue;
        }
        let stopped_here = result.cancelled;
        if stopped_here {
            outcome.cancelled = true;
        }
        let entry = if stopped_here {
            json!({"depot": depot_id, "manifest": manifest_id, "why": result.why, "refused": result.refused, "cancelled": true})
        } else {
            json!({"depot": depot_id, "manifest": manifest_id, "why": result.why, "refused": result.refused})
        };
        outcome.depots_failed.push(entry);
        if !options.keep_going {
            if !stopped_here {
                outcome.error = result.why;
            }
            break;
        }
    }

    outcome.ok = outcome.depots_failed.is_empty()
        && !outcome.cancelled
        && outcome.depots_ok.len() == depots.len();
    if !outcome.ok && outcome.depots_failed.is_empty() && outcome.cancelled {
        outcome.note = "stopped".to_string();
    }
    emit_value(
        emit,
        json!({"kind": "result", "outcome": outcome.to_dict()}),
    );
    outcome
}
