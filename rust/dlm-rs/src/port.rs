//! The Rust port of `dlm.py`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

use serde_json::Value;

pub const DEFAULT_CONNECTIONS: i64 = 4;
pub const DEFAULT_PARALLEL: i64 = 3;

/// Port of `aria2_input` (`dlm.py:202`).
pub fn aria2_input(jobs: serde_json::Value) -> Result<String, String> {
    let jobs = py_iter(normalize(jobs))?;
    let mut lines: Vec<String> = Vec::new();
    for job in &jobs {
        let raw_url = field(job, "url")?;
        let url_text = header_value(raw_url, "the URL")?;
        let url = url_text.replace(' ', "%20");
        lines.push(url);
        let dest = path_field(job, "dest")?;
        let dest_path = py_path(&dest);
        lines.push(format!("  dir={}", dest_path.parent));
        lines.push(format!("  out={}", dest_path.name));
        lines.push("  continue=true".to_string());
        lines.push("  allow-overwrite=false".to_string());
        lines.push("  auto-file-renaming=false".to_string());
        if let Some(referer) = optional_field(job, "referer")?
            && !is_falsey(&referer)
        {
            let text = header_value(&referer, "the referer")?;
            lines.push(format!("  header=Referer: {text}"));
        }
        if let Some(cookie) = optional_field(job, "cookie")?
            && !is_falsey(&cookie)
        {
            let text = header_value(&cookie, "the cookie")?;
            lines.push(format!("  header=Cookie: {text}"));
        }
    }
    Ok(if lines.is_empty() {
        String::new()
    } else {
        let mut out = lines.join("\n");
        out.push('\n');
        out
    })
}

/// Port of `aria2_argv` (`dlm.py:228`).
///
/// `connections` defaults to `DEFAULT_CONNECTIONS` in the source.
///
/// `parallel_jobs` defaults to `DEFAULT_PARALLEL` in the source.
pub fn aria2_argv(
    exe: String,
    input_path: std::path::PathBuf,
    connections: Option<i64>,
    parallel_jobs: Option<i64>,
) -> Result<Vec<String>, String> {
    let connections = connections.unwrap_or(1).clamp(1, 16);
    let parallel_jobs = parallel_jobs.unwrap_or(1).max(1);
    let input_path = input_path.to_string_lossy();
    Ok(vec![
        exe,
        format!("--input-file={input_path}"),
        format!("-x{connections}"),
        format!("-s{connections}"),
        format!("-j{parallel_jobs}"),
        "--continue=true".to_string(),
        "--file-allocation=none".to_string(),
        "--auto-file-renaming=false".to_string(),
        "--allow-overwrite=false".to_string(),
        "--max-tries=3".to_string(),
        "--retry-wait=2".to_string(),
        "--console-log-level=warn".to_string(),
        "--summary-interval=0".to_string(),
    ])
}

/// Port of `surge_eligible` (`dlm.py:309`).
pub fn surge_eligible(job: serde_json::Value) -> Result<bool, String> {
    let job = normalize(job);
    let url = field(&job, "url")?;
    let Value::String(url) = url else {
        return Err("TypeError: expected string".to_string());
    };
    let dest = path_field(&job, "dest")?;
    let dest_name = py_path(&dest).name;
    let url_name = url_name(url);
    Ok(!url_name.is_empty() && url_name == dest_name)
}

/// Port of `surge_argv` (`dlm.py:319`).
///
/// `connections` defaults to `DEFAULT_CONNECTIONS` in the source.
pub fn surge_argv(
    exe: String,
    batch_path: std::path::PathBuf,
    out_dir: std::path::PathBuf,
    connections: Option<i64>,
) -> Result<Vec<String>, String> {
    let _ = connections;
    Ok(vec![
        exe,
        "server".to_string(),
        "--output".to_string(),
        out_dir.to_string_lossy().into_owned(),
        "--batch".to_string(),
        batch_path.to_string_lossy().into_owned(),
        "--exit-when-done".to_string(),
    ])
}

/// Port of `summarise` (`dlm.py:587`).
pub fn summarise(results: serde_json::Value) -> Result<String, String> {
    let results = py_iter(normalize(results))?;
    let mut ok_count = 0usize;
    let mut skipped_count = 0usize;
    let mut failed_count = 0usize;
    let mut moved = 0i128;
    for result in &results {
        let ok = result_field(result, "ok")?;
        let skipped = result_field(result, "skipped")?;
        let ok_truth = !is_falsey(&ok);
        let skipped_truth = !is_falsey(&skipped);
        if ok_truth && !skipped_truth {
            ok_count += 1;
            moved += size_as_i128(&result_field(result, "size")?)?;
        }
        if skipped_truth {
            skipped_count += 1;
        }
        if !ok_truth {
            failed_count += 1;
        }
    }
    let mut parts = vec![format!("{ok_count} downloaded ({})", human(moved))];
    if skipped_count > 0 {
        parts.push(format!("{skipped_count} already there"));
    }
    if failed_count > 0 {
        parts.push(format!("{failed_count} failed"));
    }
    Ok(parts.join(", "))
}

fn field<'a>(obj: &'a Value, name: &str) -> Result<&'a Value, String> {
    let Value::Object(map) = obj else {
        return Err(format!("AttributeError: object has no attribute '{name}'"));
    };
    let attrs = map
        .get("$object")
        .and_then(|_| map.get("attrs"))
        .and_then(Value::as_object)
        .ok_or_else(|| format!("AttributeError: object has no attribute '{name}'"))?;
    attrs
        .get(name)
        .ok_or_else(|| format!("AttributeError: object has no attribute '{name}'"))
}

fn result_field(obj: &Value, name: &str) -> Result<Value, String> {
    let Value::Object(map) = obj else {
        return Err(format!("AttributeError: object has no attribute '{name}'"));
    };
    let marker = map.get("$object").and_then(Value::as_str);
    let attrs = marker
        .and_then(|_| map.get("attrs"))
        .and_then(Value::as_object)
        .ok_or_else(|| format!("AttributeError: object has no attribute '{name}'"))?;
    if let Some(value) = attrs.get(name) {
        return Ok(value.clone());
    }
    if marker == Some("Result") {
        return Ok(match name {
            "ok" | "skipped" => Value::Bool(false),
            "size" => Value::Number(0.into()),
            _ => Value::String(String::new()),
        });
    }
    Err(format!("AttributeError: object has no attribute '{name}'"))
}

fn optional_field(obj: &Value, name: &str) -> Result<Option<Value>, String> {
    let Value::Object(map) = obj else {
        return Err(format!("AttributeError: object has no attribute '{name}'"));
    };
    let attrs = map
        .get("$object")
        .and_then(|_| map.get("attrs"))
        .and_then(Value::as_object)
        .ok_or_else(|| format!("AttributeError: object has no attribute '{name}'"))?;
    Ok(attrs.get(name).cloned())
}

fn path_field(obj: &Value, name: &str) -> Result<String, String> {
    let value = field(obj, name)?;
    path_text(value)
}

fn path_text(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(py_path(text).text),
        Value::Object(map) => match map.get("$path") {
            Some(Value::String(text)) => Ok(py_path(text).text),
            Some(Value::Object(bytes)) => {
                let data: Vec<u8> = bytes
                    .get("$bytes")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_u64)
                            .map(|b| b as u8)
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(py_path(&String::from_utf8_lossy(&data)).text)
            }
            _ => Err("TypeError: expected str, bytes or os.PathLike object".to_string()),
        },
        _ => Err("TypeError: expected str, bytes or os.PathLike object".to_string()),
    }
}

fn is_falsey(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Number(n) => n.as_f64().is_none_or(|x| x == 0.0),
        Value::String(s) => s.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => {
            if map.is_empty() {
                return true;
            }
            if map.len() == 1 {
                if let Some(Value::String(s)) = map.get("$int") {
                    let digits = s.strip_prefix('-').unwrap_or(s);
                    return !digits.is_empty() && digits.bytes().all(|b| b == b'0');
                }
                if let Some(Value::String(s)) = map.get("$num") {
                    return s == "-0";
                }
            }
            false
        }
    }
}

fn normalize(value: Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(normalize).collect()),
        Value::Object(mut map) => {
            if map.len() == 1
                && matches!(map.get("$object"), Some(Value::Object(_)))
                && let Some(Value::Object(inner)) = map.remove("$object")
            {
                return normalize(Value::Object(inner));
            }
            Value::Object(
                map.into_iter()
                    .map(|(key, item)| (key, normalize(item)))
                    .collect(),
            )
        }
        other => other,
    }
}

fn py_iter(value: Value) -> Result<Vec<Value>, String> {
    match value {
        Value::Array(items) => Ok(items),
        Value::String(text) => Ok(text
            .chars()
            .map(|ch| Value::String(ch.to_string()))
            .collect()),
        Value::Object(map) => {
            if let Some(attrs) = map.get("attrs").and_then(Value::as_object)
                && map.contains_key("$object")
            {
                let _ = attrs;
                return Err("TypeError: object is not iterable".to_string());
            }
            if map.len() == 1
                && let Some(Value::Array(items)) = map.get("$tuple").or_else(|| map.get("$set"))
            {
                return Ok(items.clone());
            }
            if map.len() == 1
                && let Some(Value::Array(pairs)) = map.get("$dict")
            {
                return Ok(pairs
                    .iter()
                    .filter_map(|pair| pair.as_array().and_then(|p| p.first().cloned()))
                    .collect());
            }
            Ok(map.keys().cloned().map(Value::String).collect())
        }
        Value::Null => Err("TypeError: 'NoneType' object is not iterable".to_string()),
        Value::Bool(b) => Err(format!("TypeError: '{b}' object is not iterable")),
        Value::Number(_) => Err("TypeError: 'int' object is not iterable".to_string()),
    }
}

fn header_value(value: &Value, what: &str) -> Result<String, String> {
    if is_falsey(value) {
        return Ok(String::new());
    }
    let Value::String(text) = value else {
        return Err(format!(
            "TypeError: argument of type is not valid for {what}"
        ));
    };
    if text.contains('\n') || text.contains('\r') || text.contains('\0') {
        return Err(format!(
            "ValueError: {what} contains a line break or a NUL, which would become a second line in the generated request"
        ));
    }
    Ok(text.clone())
}

fn size_as_i128(value: &Value) -> Result<i128, String> {
    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i128::from(i))
            } else if let Some(u) = n.as_u64() {
                Ok(i128::from(u))
            } else if let Some(f) = n.as_f64() {
                Ok(f as i128)
            } else {
                Err("TypeError: unsupported size".to_string())
            }
        }
        Value::Object(map) => {
            if let Some(Value::String(digits)) = map.get("$int") {
                digits
                    .parse::<i128>()
                    .map_err(|_| "OverflowError: int too large".to_string())
            } else {
                Err("TypeError: unsupported size".to_string())
            }
        }
        _ => Err("TypeError: unsupported size".to_string()),
    }
}

fn human(count: i128) -> String {
    let mut value = if count < 0 { 0.0 } else { count as f64 };
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < 1024.0 || unit == "TiB" {
            if unit == "B" {
                return format!("{value:.0} {unit}");
            }
            return format!("{value:.2} {unit}");
        }
        value /= 1024.0;
    }
    format!("{value:.2} TiB")
}

fn url_name(url: &str) -> String {
    let path = urlsplit_path(url);
    let name = py_path(&path).name;
    unquote(&name)
}

fn urlsplit_path(url: &str) -> String {
    let mut start = 0usize;
    for (idx, ch) in url.char_indices() {
        if (ch as u32) <= 0x20 {
            start = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    let cleaned: String = url[start..]
        .chars()
        .filter(|c| *c != '\t' && *c != '\r' && *c != '\n')
        .collect();
    let chars: Vec<char> = cleaned.chars().collect();
    let len = chars.len();
    let mut scheme_end = None;
    if len > 0 {
        let first = chars[0];
        if first.is_ascii_alphabetic() {
            let mut j = 1usize;
            while j < len {
                let c = chars[j];
                if c == ':' {
                    scheme_end = Some(j);
                    break;
                }
                if c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.') {
                    j += 1;
                } else {
                    break;
                }
            }
        }
    }
    let mut rest_index = 0usize;
    if let Some(end) = scheme_end {
        rest_index = end + 1;
    }
    let rest = &chars[rest_index..];
    if rest.len() >= 2 && rest[0] == '/' && rest[1] == '/' {
        let mut k = 2usize;
        while k < rest.len() && !matches!(rest[k], '/' | '?' | '#') {
            k += 1;
        }
        if k < rest.len() && rest[k] == '/' {
            let mut end = k;
            while end < rest.len() && !matches!(rest[end], '?' | '#') {
                end += 1;
            }
            return rest[k..end].iter().collect();
        }
        return String::new();
    }
    let mut end = 0usize;
    while end < rest.len() && !matches!(rest[end], '?' | '#') {
        end += 1;
    }
    rest[..end].iter().collect()
}

fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
    let mut pending: Vec<u8> = Vec::new();
    let flush = |pending: &mut Vec<u8>, out: &mut String| {
        if !pending.is_empty() {
            out.push_str(&String::from_utf8_lossy(pending));
            pending.clear();
        }
    };
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex_digit(bytes[i + 1]), hex_digit(bytes[i + 2]))
        {
            pending.push((high << 4) | low);
            i += 3;
            continue;
        }
        flush(&mut pending, &mut out);
        let Some(ch) = text.get(i..).and_then(|rest| rest.chars().next()) else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut pending, &mut out);
    out
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

struct PyPath {
    text: String,
    name: String,
    parent: String,
}

#[cfg(windows)]
fn py_path(raw: &str) -> PyPath {
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let is_sep = |c: char| c == '/' || c == '\\';
    let parse_components = |slice: &[char]| -> Vec<String> {
        let mut comps: Vec<String> = Vec::new();
        let mut cur = String::new();
        for &c in slice {
            if is_sep(c) {
                if !cur.is_empty() {
                    if cur != "." {
                        comps.push(std::mem::take(&mut cur));
                    } else {
                        cur.clear();
                    }
                }
            } else {
                cur.push(c);
            }
        }
        if !cur.is_empty() && cur != "." {
            comps.push(cur);
        }
        comps
    };
    if len >= 2 && chars[0].is_ascii_alphabetic() && chars[1] == ':' {
        let drive = format!("{}{}", chars[0], chars[1]);
        let mut i = 2usize;
        let rooted = i < len && is_sep(chars[i]);
        if rooted {
            while i < len && is_sep(chars[i]) {
                i += 1;
            }
        }
        let comps = parse_components(&chars[i..]);
        if rooted {
            let prefix = format!("{drive}\\");
            let text = if comps.is_empty() {
                prefix.clone()
            } else {
                format!("{prefix}{}", comps.join("\\"))
            };
            let name = comps.last().cloned().unwrap_or_default();
            let parent = if comps.len() <= 1 {
                prefix
            } else {
                format!("{prefix}{}", comps[..comps.len() - 1].join("\\"))
            };
            return PyPath { text, name, parent };
        }
        let text = if comps.is_empty() {
            drive.clone()
        } else {
            format!("{drive}{}", comps.join("\\"))
        };
        let name = comps.last().cloned().unwrap_or_default();
        let parent = if comps.len() <= 1 {
            drive
        } else {
            format!("{drive}{}", comps[..comps.len() - 1].join("\\"))
        };
        return PyPath { text, name, parent };
    }
    if len > 0 && is_sep(chars[0]) {
        let mut leading = 0usize;
        while leading < len && is_sep(chars[leading]) {
            leading += 1;
        }
        let comps = parse_components(&chars[leading..]);
        if comps.is_empty() {
            let text = "\\".repeat(leading);
            return PyPath {
                parent: text.clone(),
                text,
                name: String::new(),
            };
        }
        if leading >= 2 {
            let prefix = "\\".repeat(leading);
            if leading == 2 && comps.len() == 2 {
                let text = format!("{prefix}{}\\{}", comps[0], comps[1]) + "\\";
                return PyPath {
                    parent: text.clone(),
                    text,
                    name: String::new(),
                };
            }
            let text = format!("{prefix}{}", comps.join("\\"));
            let name = comps.last().cloned().unwrap_or_default();
            let parent = if comps.len() <= 1 {
                format!("{prefix}{}", comps.join("\\"))
            } else if comps.len() == 3 && leading == 2 {
                format!("{prefix}{}\\", comps[..2].join("\\")) + ""
            } else {
                format!("{prefix}{}", comps[..comps.len() - 1].join("\\"))
            };
            return PyPath { text, name, parent };
        }
        let text = format!("\\{}", comps.join("\\"));
        let name = comps.last().cloned().unwrap_or_default();
        let parent = if comps.len() <= 1 {
            "\\".to_string()
        } else {
            format!("\\{}", comps[..comps.len() - 1].join("\\"))
        };
        return PyPath { text, name, parent };
    }
    let comps = parse_components(&chars);
    if comps.is_empty() {
        return PyPath {
            text: ".".to_string(),
            name: String::new(),
            parent: ".".to_string(),
        };
    }
    let text = comps.join("\\");
    let name = comps.last().cloned().unwrap_or_default();
    let parent = if comps.len() <= 1 {
        ".".to_string()
    } else {
        comps[..comps.len() - 1].join("\\")
    };
    PyPath { text, name, parent }
}

#[cfg(not(windows))]
fn py_path(raw: &str) -> PyPath {
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let parse_components = |slice: &[char]| -> Vec<String> {
        let mut comps: Vec<String> = Vec::new();
        let mut cur = String::new();
        for &c in slice {
            if c == '/' {
                if !cur.is_empty() && cur != "." {
                    comps.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
            } else {
                cur.push(c);
            }
        }
        if !cur.is_empty() && cur != "." {
            comps.push(cur);
        }
        comps
    };
    if len > 0 && chars[0] == '/' {
        let double = len >= 2 && chars[1] == '/' && !(len >= 3 && chars[2] == '/');
        let mut leading = 0usize;
        while leading < len && chars[leading] == '/' {
            leading += 1;
        }
        let comps = parse_components(&chars[leading..]);
        let prefix = if double { "//" } else { "/" };
        let text = if comps.is_empty() {
            prefix.to_string()
        } else {
            format!("{prefix}{}", comps.join("/"))
        };
        let name = comps.last().cloned().unwrap_or_default();
        let parent = if comps.is_empty() {
            prefix.to_string()
        } else if comps.len() <= 1 {
            prefix.to_string()
        } else {
            format!("{prefix}{}", comps[..comps.len() - 1].join("/"))
        };
        return PyPath { text, name, parent };
    }
    let comps = parse_components(&chars);
    if comps.is_empty() {
        return PyPath {
            text: ".".to_string(),
            name: String::new(),
            parent: ".".to_string(),
        };
    }
    let text = comps.join("/");
    let name = comps.last().cloned().unwrap_or_default();
    let parent = if comps.len() <= 1 {
        ".".to_string()
    } else {
        comps[..comps.len() - 1].join("/")
    };
    PyPath { text, name, parent }
}
// ------------------------------------------------------------- orchestration

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command as Program, Stdio}; // SPAWNS: aria2c and surge, as the original does
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Starts a child with no console window on Windows, so a GUI run does not
/// open a command prompt for every helper it starts.
fn no_window(command: Program) -> Program {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command = command;
        command.creation_flags(0x0800_0000);
        command
    }
    #[cfg(not(windows))]
    {
        command
    }
}

/// Port of `ENGINES` / `DEFAULT_ENGINE`.
pub const ENGINES: [&str; 3] = ["aria2", "surge", "builtin"];
pub const DEFAULT_ENGINE: &str = "auto";
pub const ARIA2_NAMES: [&str; 2] = ["aria2c", "aria2c.exe"];
pub const SURGE_NAMES: [&str; 2] = ["surge", "surge.exe"];
pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36";
const TIMEOUT: u64 = 60;
const ATTEMPTS: usize = 3;
const CHUNK: usize = 1 << 20;

/// Port of `Job` (`dlm.py:82`).
#[derive(Clone, Debug)]
pub struct Job {
    pub url: String,
    pub dest: PathBuf,
    pub referer: String,
    pub cookie: String,
    pub name: String,
    pub skip_existing: bool,
}

impl Job {
    pub fn label(&self) -> String {
        if self.name.is_empty() {
            self.dest
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            self.name.clone()
        }
    }
}

/// Port of `Result` (`dlm.py:101`).
#[derive(Clone, Debug, Default)]
pub struct DlmResult {
    pub url: String,
    pub dest: String,
    pub name: String,
    pub ok: bool,
    pub engine: String,
    pub size: i64,
    pub skipped: bool,
    pub reason: String,
    pub seconds: f64,
}

impl DlmResult {
    pub fn to_dict(&self) -> serde_json::Value {
        serde_json::json!({
            "url": self.url,
            "dest": self.dest,
            "name": self.name,
            "ok": self.ok,
            "engine": self.engine,
            "size": self.size,
            "skipped": self.skipped,
            "reason": self.reason,
            "seconds": (self.seconds * 100.0).round() / 100.0,
        })
    }
}

fn file_size(path: &Path) -> i64 {
    std::fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len() as i64)
        .unwrap_or(0)
}

/// Port of `locate` (`dlm.py:120`): like `shutil.which`, limited to an executable file.
pub fn locate(engine: &str) -> String {
    let names: &[&str] = match engine {
        "aria2" => &ARIA2_NAMES,
        "surge" => &SURGE_NAMES,
        _ => &[],
    };
    let Some(path) = std::env::var_os("PATH") else {
        return String::new();
    };
    for name in names {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    String::new()
}

/// Port of `available` (`dlm.py:137`).
pub fn available() -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = ENGINES
        .iter()
        .filter(|engine| **engine != "builtin")
        .map(|engine| ((*engine).to_string(), locate(engine)))
        .collect();
    found.push(("builtin".to_string(), String::new()));
    found
}

/// Port of `choose` (`dlm.py:150`).
pub fn choose(engine: &str, mut emit: Option<&mut dyn FnMut(&str)>) -> String {
    let wanted = if engine.is_empty() {
        DEFAULT_ENGINE
    } else {
        engine
    }
    .trim()
    .to_lowercase();
    if wanted.is_empty() || wanted == "auto" {
        for candidate in ["aria2", "surge"] {
            if !locate(candidate).is_empty() {
                return candidate.to_string();
            }
        }
        return "builtin".to_string();
    }
    if !ENGINES.contains(&wanted.as_str()) {
        if let Some(say) = emit.as_mut() {
            say(&format!(
                "unknown download engine {wanted:?}; using the built-in one (known: {})",
                ENGINES.join(", ")
            ));
        }
        return "builtin".to_string();
    }
    if wanted == "builtin" {
        return "builtin".to_string();
    }
    if !locate(&wanted).is_empty() {
        return wanted;
    }
    if let Some(say) = emit.as_mut() {
        say(&format!(
            "{wanted} is not installed, so the built-in downloader is used instead (`zaku tools status` reports what is missing)"
        ));
    }
    "builtin".to_string()
}

fn job_value(job: &Job) -> serde_json::Value {
    serde_json::json!({
        "$object": "Job",
        "attrs": {
            "url": job.url,
            "dest": {"$path": job.dest.to_string_lossy()},
            "referer": job.referer,
            "cookie": job.cookie,
            "name": job.name,
            "skip_existing": job.skip_existing,
        }
    })
}

fn temp_workdir(prefix: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("{prefix}{}-{stamp}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Port of `_tail` (`dlm.py:376`).
pub fn tail(output: &str, lines: usize) -> String {
    let kept: Vec<&str> = output
        .trim()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let start = kept.len().saturating_sub(lines);
    kept[start..].join(" | ")
}

/// Port of `_aria2` (`dlm.py:250`).
pub fn run_aria2(
    jobs: &[Job],
    exe: &str,
    connections: i64,
    emit: &mut dyn FnMut(&str),
) -> Vec<DlmResult> {
    let values: Vec<serde_json::Value> = jobs.iter().map(job_value).collect();
    let body = match aria2_input(serde_json::Value::Array(values)) {
        Ok(body) => body,
        Err(err) => {
            emit(&format!("aria2 batch could not be written: {err}"));
            return Vec::new();
        }
    };
    if body.is_empty() {
        return Vec::new();
    }
    let work = temp_workdir("zaku-aria2-");
    let batch = work.join("jobs.txt");
    if let Err(err) = std::fs::write(&batch, &body) {
        emit(&format!("aria2 batch could not be written: {err}"));
        let _ = std::fs::remove_dir_all(&work);
        return Vec::new();
    }
    let argv = match aria2_argv(
        exe.to_string(),
        batch.clone(),
        Some(connections),
        Some(DEFAULT_PARALLEL),
    ) {
        Ok(argv) => argv,
        Err(err) => {
            emit(&format!("aria2 could not be started: {err}"));
            let _ = std::fs::remove_dir_all(&work);
            return Vec::new();
        }
    };
    let started = Instant::now();
    let (code, output) = match no_window(Program::new(&argv[0]))
        .args(&argv[1..])
        .stdin(Stdio::null())
        .output()
    {
        Ok(done) => {
            let stdout = String::from_utf8_lossy(&done.stdout);
            let stderr = String::from_utf8_lossy(&done.stderr);
            (done.status.code().unwrap_or(1), format!("{stdout}{stderr}"))
        }
        Err(err) => (1, format!("OSError: {err}")),
    };
    let elapsed = started.elapsed().as_secs_f64();
    let mut results = Vec::new();
    for job in jobs {
        let size = file_size(&job.dest);
        let ok = size > 0;
        let reason = if ok {
            String::new()
        } else if code == 0 {
            format!(
                "aria2 exited {code} and wrote nothing to {}",
                job.dest.display()
            )
        } else {
            format!("aria2 exited {code}: {}", tail(&output, 3))
        };
        results.push(DlmResult {
            url: job.url.clone(),
            dest: job.dest.to_string_lossy().into_owned(),
            name: job.label(),
            ok,
            engine: "aria2".to_string(),
            size,
            skipped: false,
            reason,
            seconds: elapsed,
        });
    }
    if code != 0 {
        emit(&format!("aria2 exited {code}"));
        for line in tail(&output, 6).split(" | ") {
            if !line.trim().is_empty() {
                emit(&format!("  {}", line.trim()));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    results
}

/// Port of `_surge` (`dlm.py:339`).
pub fn run_surge(
    jobs: &[Job],
    exe: &str,
    connections: i64,
    emit: &mut dyn FnMut(&str),
) -> Vec<DlmResult> {
    let mut groups: Vec<(PathBuf, Vec<&Job>)> = Vec::new();
    for job in jobs {
        let parent = job.dest.parent().map(Path::to_path_buf).unwrap_or_default();
        if let Some(existing) = groups.iter_mut().find(|(dir, _)| *dir == parent) {
            existing.1.push(job);
        } else {
            groups.push((parent, vec![job]));
        }
    }
    let mut results = Vec::new();
    for (out_dir, group) in &groups {
        let _ = std::fs::create_dir_all(out_dir);
        let work = temp_workdir("zaku-surge-");
        let batch = work.join("urls.txt");
        let mut text = String::new();
        for job in group {
            text.push_str(&job.url);
            text.push('\n');
        }
        if let Err(err) = std::fs::write(&batch, &text) {
            emit(&format!("surge batch could not be written: {err}"));
            let _ = std::fs::remove_dir_all(&work);
            continue;
        }
        let argv = match surge_argv(
            exe.to_string(),
            batch.clone(),
            out_dir.clone(),
            Some(connections),
        ) {
            Ok(argv) => argv,
            Err(err) => {
                emit(&format!("surge could not be started: {err}"));
                let _ = std::fs::remove_dir_all(&work);
                continue;
            }
        };
        let started = Instant::now();
        let (code, output) = match no_window(Program::new(&argv[0]))
            .args(&argv[1..])
            .stdin(Stdio::null())
            .output()
        {
            Ok(done) => {
                let stdout = String::from_utf8_lossy(&done.stdout);
                let stderr = String::from_utf8_lossy(&done.stderr);
                (done.status.code().unwrap_or(1), format!("{stdout}{stderr}"))
            }
            Err(err) => (1, format!("OSError: {err}")),
        };
        let elapsed = started.elapsed().as_secs_f64();
        let _ = std::fs::remove_dir_all(&work);
        for job in group {
            let size = file_size(&job.dest);
            let ok = size > 0;
            let reason = if ok {
                String::new()
            } else if code == 0 {
                format!(
                    "surge exited {code} and wrote nothing to {}",
                    job.dest.display()
                )
            } else {
                format!("surge exited {code}: {}", tail(&output, 3))
            };
            results.push(DlmResult {
                url: job.url.clone(),
                dest: job.dest.to_string_lossy().into_owned(),
                name: job.label(),
                ok,
                engine: "surge".to_string(),
                size,
                skipped: false,
                reason,
                seconds: elapsed,
            });
        }
        if code != 0 {
            emit(&format!("surge exited {code}"));
            for line in tail(&output, 6).split(" | ") {
                if !line.trim().is_empty() {
                    emit(&format!("  {}", line.trim()));
                }
            }
        }
    }
    results
}

pub enum SingleError {
    Cancelled,
    Failed(String),
}

/// Port of `_single` (`dlm.py:388`): one resumable connection over ureq.
pub fn single(
    url: &str,
    dest: &Path,
    referer: &str,
    cookie: &str,
    emit: &mut dyn FnMut(&str),
    cancel: Option<&dyn Fn() -> bool>,
) -> Result<i64, SingleError> {
    if let Some(parent) = dest.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        return Err(SingleError::Failed(format!("OSError: {err}")));
    }
    let mut have = file_size(dest).max(0) as u64;
    let mut last = String::new();
    for attempt in 0..ATTEMPTS {
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(TIMEOUT)))
            .http_status_as_error(false)
            .proxy(ureq::Proxy::try_from_env())
            .tls_config(tls)
            .build();
        let agent: ureq::Agent = config.into();
        let mut request = agent
            .get(url)
            .header("User-Agent", UA)
            .header("Accept", "*/*");
        if !referer.is_empty() {
            request = request.header("Referer", referer);
        }
        if !cookie.is_empty() {
            request = request.header("Cookie", cookie);
        }
        if have > 0 {
            request = request.header("Range", &format!("bytes={have}-"));
        }
        match request.call() {
            Ok(mut response) => {
                let status = response.status().as_u16();
                if !(200..300).contains(&status) {
                    last = format!("HTTPError: HTTP Error {status}");
                } else {
                    if have > 0 && status != 206 {
                        have = 0;
                    }
                    let open = if have > 0 {
                        std::fs::OpenOptions::new().append(true).open(dest)
                    } else {
                        std::fs::File::create(dest)
                    };
                    match open {
                        Err(err) => last = format!("OSError: {err}"),
                        Ok(mut handle) => {
                            let mut reader = response.body_mut().as_reader();
                            let mut buffer = vec![0u8; CHUNK];
                            let mut failed = None;
                            loop {
                                if let Some(stop) = cancel
                                    && stop()
                                {
                                    return Err(SingleError::Cancelled);
                                }
                                match reader.read(&mut buffer) {
                                    Ok(0) => break,
                                    Ok(count) => {
                                        if let Err(err) = handle.write_all(&buffer[..count]) {
                                            failed = Some(format!("OSError: {err}"));
                                            break;
                                        }
                                        have += count as u64;
                                    }
                                    Err(err) => {
                                        failed = Some(format!("OSError: {err}"));
                                        break;
                                    }
                                }
                            }
                            match failed {
                                Some(err) => last = err,
                                None => {
                                    let size = file_size(dest);
                                    if size > 0 {
                                        return Ok(size);
                                    }
                                    last = "empty response".to_string();
                                }
                            }
                        }
                    }
                }
            }
            Err(err) => last = format!("URLError: {err}"),
        }
        if attempt < ATTEMPTS - 1 {
            emit(&format!("  {}: retrying after {last}", dest.display()));
            std::thread::sleep(Duration::from_secs_f64(2.0 * (attempt + 1) as f64));
        }
    }
    Err(SingleError::Failed(format!(
        "OSError: download failed after {ATTEMPTS} attempts: {last}"
    )))
}

/// Port of `_builtin` (`dlm.py:441`). One resumable connection per job over
/// ureq; when cancelled it records `stopped` and stops the queue.
pub fn run_builtin(
    jobs: &[Job],
    emit: &mut dyn FnMut(&str),
    cancel: Option<&dyn Fn() -> bool>,
) -> (Vec<DlmResult>, bool) {
    let mut results = Vec::new();
    let mut cancelled = false;
    for job in jobs {
        let started = Instant::now();
        let outcome = single(&job.url, &job.dest, &job.referer, &job.cookie, emit, cancel);
        let seconds = started.elapsed().as_secs_f64();
        let result = match outcome {
            Ok(size) => DlmResult {
                url: job.url.clone(),
                dest: job.dest.to_string_lossy().into_owned(),
                name: job.label(),
                ok: size > 0,
                engine: "builtin".to_string(),
                size,
                skipped: false,
                reason: if size > 0 {
                    String::new()
                } else {
                    "nothing was written".to_string()
                },
                seconds,
            },
            Err(SingleError::Cancelled) => {
                cancelled = true;
                DlmResult {
                    url: job.url.clone(),
                    dest: job.dest.to_string_lossy().into_owned(),
                    name: job.label(),
                    ok: false,
                    engine: "builtin".to_string(),
                    size: file_size(&job.dest),
                    skipped: false,
                    reason: "stopped".to_string(),
                    seconds,
                }
            }
            Err(SingleError::Failed(reason)) => DlmResult {
                url: job.url.clone(),
                dest: job.dest.to_string_lossy().into_owned(),
                name: job.label(),
                ok: false,
                engine: "builtin".to_string(),
                size: file_size(&job.dest),
                skipped: false,
                reason,
                seconds,
            },
        };
        emit(&format!(
            "  {}: {}{}",
            result.name,
            human(i128::from(result.size)),
            if result.ok {
                String::new()
            } else {
                format!("  !! {}", result.reason)
            }
        ));
        results.push(result);
        if cancelled {
            break;
        }
    }
    (results, cancelled)
}

fn lookup<'a>(results: &'a [DlmResult], url: &str) -> Option<&'a DlmResult> {
    results.iter().find(|r| r.url == url)
}

/// Port of `run` (`dlm.py:521`).
pub fn run_downloads(
    jobs: &[Job],
    engine: &str,
    connections: i64,
    mut emit: Option<&mut dyn FnMut(&str)>,
    cancel: Option<&dyn Fn() -> bool>,
    force: bool,
) -> Vec<DlmResult> {
    let mut say = |line: &str| {
        if let Some(callback) = emit.as_mut() {
            callback(line);
        }
    };
    let queue: Vec<&Job> = jobs.iter().filter(|job| !job.url.is_empty()).collect();
    let mut out: Vec<DlmResult> = Vec::new();
    let mut pending: Vec<&Job> = Vec::new();
    for job in queue {
        let size = file_size(&job.dest);
        if job.skip_existing && !force && job.dest.is_file() && size > 0 {
            out.push(DlmResult {
                url: job.url.clone(),
                dest: job.dest.to_string_lossy().into_owned(),
                name: job.label(),
                ok: true,
                engine: String::new(),
                size,
                skipped: true,
                reason: "already on disk".to_string(),
                seconds: 0.0,
            });
        } else {
            pending.push(job);
        }
    }
    if pending.is_empty() {
        return out;
    }
    let picked = choose(engine, Some(&mut say));
    let mut results: Vec<DlmResult>;
    if picked == "builtin" {
        let owned: Vec<Job> = pending.iter().map(|j| (*j).clone()).collect();
        let (found, _) = run_builtin(&owned, &mut say, cancel);
        results = found;
    } else if picked == "aria2" {
        let owned: Vec<Job> = pending.iter().map(|j| (*j).clone()).collect();
        results = run_aria2(&owned, &locate("aria2"), connections, &mut say);
    } else {
        let mut eligible: Vec<Job> = Vec::new();
        let mut leftover: Vec<Job> = Vec::new();
        for job in &pending {
            let value = job_value(job);
            let ok = surge_eligible(value).unwrap_or(false);
            if ok {
                eligible.push((*job).clone());
            } else {
                leftover.push((*job).clone());
            }
        }
        if !leftover.is_empty() {
            let names: Vec<String> = leftover.iter().take(4).map(Job::label).collect();
            say(&format!(
                "{} file(s) cannot be named from their URL, so the built-in downloader takes them: {}{}",
                leftover.len(),
                names.join(", "),
                if leftover.len() > 4 { " ..." } else { "" }
            ));
        }
        results = if eligible.is_empty() {
            Vec::new()
        } else {
            run_surge(&eligible, &locate("surge"), connections, &mut say)
        };
        let stranded: Vec<Job> = eligible
            .iter()
            .filter(|job| lookup(&results, &job.url).map(|r| !r.ok).unwrap_or(true))
            .cloned()
            .collect();
        if !stranded.is_empty() {
            say(&format!(
                "surge left {} file(s) unfetched; finishing them on the built-in downloader",
                stranded.len()
            ));
            results.retain(|r| !stranded.iter().any(|job| job.url == r.url));
            let mut combined: Vec<Job> = stranded;
            combined.extend(leftover);
            let (found, _) = run_builtin(&combined, &mut say, cancel);
            results.extend(found);
        } else if !leftover.is_empty() {
            let (found, _) = run_builtin(&leftover, &mut say, cancel);
            results.extend(found);
        }
    }
    for job in &pending {
        if let Some(found) = lookup(&results, &job.url) {
            out.push(found.clone());
        } else {
            out.push(DlmResult {
                url: job.url.clone(),
                dest: job.dest.to_string_lossy().into_owned(),
                name: job.label(),
                engine: picked.clone(),
                reason: "the engine returned nothing".to_string(),
                ..DlmResult::default()
            });
        }
    }
    out
}
