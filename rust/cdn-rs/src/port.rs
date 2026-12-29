//! The Rust port of `cdn.py`.

#![forbid(unsafe_code)]

#[cfg(feature = "python-module")]
use pyo3::prelude::*;
use serde_json::{Map, Number, Value, json};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const PAYLOAD_MAGIC: u32 = 0x71F6_17D0;
const METADATA_MAGIC: u32 = 0x1F48_12BE;
const SIGNATURE_MAGIC: u32 = 0x1B81_B817;
const END_MAGIC: u32 = 0x32C4_15AB;

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36";
const MIRROR_TIMEOUT: i64 = 120;
const RETRY_AFTER_CAP: i64 = 5;
const LZMA_MAGIC: &[u8] = b"VZa";
const ZSTD_MAGIC: &[u8] = b"VSZ";
const VZ: &[u8] = b"zv";
const VSZ: &[u8] = b"zsv";

const MIRROR_MISSING: &str = "no mirror had that build";
const MIRROR_FAILED: &str = "a mirror did not answer";
const DEFAULT_MIRRORS: &[&str] = &["https://manifest.luastools.xyz/m/{depot}/{manifest}"];

struct ChunkOut {
    sha: Vec<u8>,
    offset: u128,
    crc: Vec<u8>,
    size: u128,
    compressed: u128,
}

struct EntryOut {
    path: String,
    size: u128,
    sha: Vec<u8>,
    name_sha: Vec<u8>,
    chunks: Vec<ChunkOut>,
}

pub struct ManifestScan {
    entries: Vec<EntryOut>,
    why: String,
}

#[cfg(feature = "python-module")]
impl crate::pyconv::ToPy for ManifestScan {
    fn to_py(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        use pyo3::types::{PyBytes, PyDict, PyList, PyTuple};
        let cdn = py.import("cdn")?;
        let chunk_cls = cdn.getattr("Chunk")?;
        let entry_cls = cdn.getattr("FileEntry")?;
        let entries = PyDict::new(py);
        for entry in &self.entries {
            let mut chunks = Vec::with_capacity(entry.chunks.len());
            for chunk in &entry.chunks {
                let obj = chunk_cls.call1((
                    PyBytes::new(py, &chunk.sha),
                    py_uint(py, chunk.offset)?,
                    PyBytes::new(py, &chunk.crc),
                    py_uint(py, chunk.size)?,
                    py_uint(py, chunk.compressed)?,
                ))?;
                chunks.push(obj);
            }
            let chunk_list = PyList::new(py, chunks)?;
            let obj = entry_cls.call1((
                entry.path.as_str(),
                py_uint(py, entry.size)?,
                PyBytes::new(py, &entry.sha),
                PyBytes::new(py, &entry.name_sha),
                chunk_list,
            ))?;
            entries.set_item(entry.path.as_str(), obj)?;
        }
        let why = pyo3::types::PyString::new(py, &self.why);
        let tuple = PyTuple::new(py, [entries.into_any(), why.into_any()])?;
        Ok(tuple.into_any().unbind())
    }
}

#[cfg(feature = "python-module")]
fn py_uint(py: Python<'_>, n: u128) -> PyResult<Py<PyAny>> {
    if n <= i64::MAX as u128 {
        return Ok((n as i64).into_pyobject(py)?.into_any().unbind());
    }
    let builtins = py.import("builtins")?;
    let int_fn = builtins.getattr("int")?;
    Ok(int_fn.call1((n.to_string(),))?.unbind())
}

#[cfg(not(feature = "python-module"))]
impl ManifestScan {
    /// Pure-build view of the `(entries, why)` pair the Python binding returns.
    pub fn to_value(&self) -> Value {
        let mut entries = Map::new();
        for entry in &self.entries {
            let chunks: Vec<Value> = entry
                .chunks
                .iter()
                .map(|chunk| {
                    json!({
                        "sha": bytes_hex(&chunk.sha),
                        "offset": int_value(chunk.offset),
                        "crc": bytes_hex(&chunk.crc),
                        "size": int_value(chunk.size),
                        "compressed": int_value(chunk.compressed),
                    })
                })
                .collect();
            entries.insert(
                entry.path.clone(),
                json!({
                    "path": entry.path,
                    "size": int_value(entry.size),
                    "sha": bytes_hex(&entry.sha),
                    "name_sha": bytes_hex(&entry.name_sha),
                    "chunks": chunks,
                }),
            );
        }
        json!([Value::Object(entries), self.why.clone()])
    }
}

#[cfg(not(feature = "python-module"))]
fn bytes_hex(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 2);
    for byte in data {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn int_value(n: u128) -> Value {
    if n <= u64::MAX as u128 {
        Value::Number(Number::from(n as u64))
    } else {
        json!({"$int": n.to_string()})
    }
}

// ------------------------------------------------------------------ text and paths

fn is_py_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0b}'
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

fn py_printable(c: char) -> bool {
    use unicode_general_category::{GeneralCategory as G, get_general_category};
    if c == ' ' {
        return true;
    }
    !matches!(
        get_general_category(c),
        G::Control
            | G::Format
            | G::Surrogate
            | G::PrivateUse
            | G::Unassigned
            | G::LineSeparator
            | G::ParagraphSeparator
            | G::SpaceSeparator
    )
}

fn py_repr_str(text: &str) -> String {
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
            c if !py_printable(c) => {
                let code = c as u32;
                if code <= 0xFF {
                    out.push_str(&format!("\\x{code:02x}"));
                } else if code <= 0xFFFF {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    out.push_str(&format!("\\U{code:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn py_isdigit(text: &str) -> bool {
    if text.is_ascii() {
        return !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    }
    !text.is_empty() && text.chars().all(is_py_digit_char)
}

fn py_decimal_digit(c: char) -> Option<u8> {
    const STARTS: &[u32] = &[
        0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66,
        0x0CE6, 0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946,
        0x19D0, 0x1A80, 0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0,
        0xA9F0, 0xAA50, 0xABF0, 0xFF10, 0x104A0, 0x10D30, 0x10D40, 0x11066, 0x110F0, 0x11136,
        0x111D0, 0x112F0, 0x11450, 0x114D0, 0x11650, 0x116C0, 0x116D0, 0x116DA, 0x11730, 0x118E0,
        0x11950, 0x11BF0, 0x11C50, 0x11D50, 0x11DA0, 0x11F50, 0x16130, 0x16A60, 0x16AC0, 0x16B50,
        0x16D70, 0x1CCF0, 0x1D7CE, 0x1D7D8, 0x1D7E2, 0x1D7EC, 0x1D7F6, 0x1E140, 0x1E2F0, 0x1E4F0,
        0x1E5F1, 0x1E950, 0x1FBF0,
    ];
    let code = c as u32;
    STARTS
        .iter()
        .find(|start| code >= **start && code < **start + 10)
        .map(|start| (code - *start) as u8)
}

fn is_py_digit_char(c: char) -> bool {
    if c.is_ascii_digit() {
        return true;
    }
    matches!(
        c,
        '²' | '³'
            | '¹'
            | '⁰'
            | '⁴'
            | '⁵'
            | '⁶'
            | '⁷'
            | '⁸'
            | '⁹'
            | '₀'
            | '₁'
            | '₂'
            | '₃'
            | '₄'
            | '₅'
            | '₆'
            | '₇'
            | '₈'
            | '₉'
    ) || (!c.is_ascii() && c.is_numeric() && !matches!(c, '½' | '⅓' | '⅔' | '¼' | '¾' | 'Ⅻ' | 'Ⅰ'))
}

#[cfg(not(windows))]
fn posix_path(text: &str) -> String {
    if text.is_empty() {
        return ".".to_string();
    }
    let rooted = text.starts_with('/');
    let double = text.starts_with("//") && !text.starts_with("///");
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split('/') {
        match part {
            "" | "." => {}
            other => parts.push(other),
        }
    }
    let mut out = String::new();
    if double {
        out.push('/');
    }
    if rooted {
        out.push('/');
    }
    out.push_str(&parts.join("/"));
    if out.is_empty() { "/".to_string() } else { out }
}

#[cfg(windows)]
fn win_path(text: &str) -> String {
    let text = text.replace('/', "\\");
    if text.is_empty() {
        return ".".to_string();
    }
    let mut rest = text.as_str();
    let mut anchor = String::new();
    let mut rooted = false;
    if rest.starts_with("\\\\?\\") || rest.starts_with("\\\\.\\") {
        anchor = rest[..4].to_string();
        rest = &rest[4..];
    } else if let Some(after) = rest.strip_prefix("\\\\") {
        let mut parts = after.splitn(3, '\\');
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        if !server.is_empty() && !share.is_empty() {
            anchor = format!("\\\\{server}\\{share}");
            rest = parts.next().unwrap_or("");
            rooted = true;
        } else {
            anchor = "\\\\".to_string();
            rest = after;
            rooted = true;
        }
    }
    if anchor.is_empty() {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
            anchor = rest[..2].to_string();
            rest = &rest[2..];
            rooted = rest.starts_with('\\');
        } else if rest.starts_with('\\') {
            rooted = true;
        }
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('\\') {
        match part {
            "" | "." => {}
            ".." => parts.push(".."),
            other => parts.push(other),
        }
    }
    let unc = anchor.starts_with("\\\\")
        && !anchor.starts_with("\\\\?\\")
        && !anchor.starts_with("\\\\.\\");
    let mut out = anchor;
    if rooted && !unc {
        out.push('\\');
    }
    if unc && !parts.is_empty() {
        out.push('\\');
    }
    out.push_str(&parts.join("\\"));
    if out.is_empty() { ".".to_string() } else { out }
}

#[cfg(windows)]
fn py_path_str(text: &str) -> String {
    win_path(text)
}

#[cfg(not(windows))]
fn py_path_str(text: &str) -> String {
    posix_path(text)
}

#[cfg(windows)]
fn win_basename(text: &str) -> String {
    let trimmed = text.trim_end_matches(['\\', '/']);
    match trimmed.rfind(['\\', '/']) {
        Some(index) => trimmed[index + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

#[cfg(windows)]
fn win_dirname(text: &str) -> String {
    let trimmed = text.trim_end_matches(['\\', '/']);
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return format!("{trimmed}\\");
    }
    match trimmed.rfind(['\\', '/']) {
        Some(0) => "\\".to_string(),
        Some(index) if index == 2 && trimmed.as_bytes()[1] == b':' => trimmed[..=index].to_string(),
        Some(index) => trimmed[..index].to_string(),
        None => String::new(),
    }
}

#[cfg(windows)]
fn expand_user(text: &str) -> String {
    let Some(rest) = text.strip_prefix('~') else {
        return text.to_string();
    };
    let mut i = 1usize;
    for (offset, ch) in rest.char_indices() {
        if ch == '\\' || ch == '/' {
            break;
        }
        i = 1 + offset + ch.len_utf8();
    }
    let mut userhome = match std::env::var("USERPROFILE") {
        Ok(profile) if !profile.is_empty() => profile,
        _ => {
            let drive = std::env::var("HOMEDRIVE").unwrap_or_default();
            let Ok(home) = std::env::var("HOMEPATH") else {
                return text.to_string();
            };
            if drive.is_empty() && home.is_empty() {
                return text.to_string();
            }
            if !drive.is_empty() && !home.is_empty() && !home.starts_with(['\\', '/']) {
                format!("{drive}\\{home}")
            } else {
                format!("{drive}{home}")
            }
        }
    };
    if i > 1 {
        let target = &text[1..i];
        let current = std::env::var("USERNAME").ok();
        if current.as_deref() != Some(target) {
            if current.as_deref() != Some(win_basename(&userhome).as_str()) {
                return text.to_string();
            }
            let parent = win_dirname(&userhome);
            userhome = if parent.is_empty() {
                target.to_string()
            } else {
                format!("{parent}\\{target}")
            };
        }
    }
    format!("{userhome}{}", &text[i..])
}

#[cfg(not(windows))]
fn expand_user(text: &str) -> String {
    let Some(rest) = text.strip_prefix('~') else {
        return text.to_string();
    };
    let (user, tail) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if user.is_empty() {
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return format!("{home}{tail}");
            }
        }
        return text.to_string();
    }
    if let Ok(passwd) = fs::read_to_string("/etc/passwd") {
        for line in passwd.lines() {
            let fields: Vec<&str> = line.split(':').collect();
            if fields.len() >= 6 && fields[0] == user {
                return format!("{}{tail}", fields[5]);
            }
        }
    }
    text.to_string()
}

fn join_text(base: &str, name: &str) -> String {
    if base.is_empty() {
        return name.to_string();
    }
    if base.ends_with(['\\', '/']) {
        format!("{base}{name}")
    } else {
        format!("{base}{}{name}", std::path::MAIN_SEPARATOR)
    }
}

fn parent_text(text: &str) -> String {
    let path = Path::new(text);
    match path.parent() {
        Some(parent) => {
            let value = parent.to_string_lossy();
            if value.is_empty() {
                ".".to_string()
            } else {
                py_path_str(&value)
            }
        }
        None => text.to_string(),
    }
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => {
            if (o.len() == 1 && (o.contains_key("$path") || o.contains_key("$repr")))
                || (o.len() == 2 && o.contains_key("$object") && o.contains_key("attrs"))
            {
                true
            } else if o.len() == 1 && o.contains_key("$bytes") {
                !o.get("$bytes")
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty)
            } else {
                !o.is_empty()
            }
        }
    }
}

fn value_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(o) if o.len() == 1 && o.contains_key("$path") => "WindowsPath",
        Value::Object(_) => "dict",
    }
}

fn path_arg(value: &Value) -> Result<String, String> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Object(o) if o.len() == 1 && o.contains_key("$path") => {
            let Some(inner) = o.get("$path") else {
                return Err(
                    "TypeError: expected str, bytes or os.PathLike object, not object".to_string(),
                );
            };
            match inner {
                Value::String(s) => Ok(s.clone()),
                Value::Object(m) if m.len() == 1 && m.contains_key("$bytes") => {
                    let bytes: Vec<u8> = m
                        .get("$bytes")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|b| b.as_u64())
                                .map(|b| b as u8)
                                .collect()
                        })
                        .unwrap_or_default();
                    Ok(String::from_utf8_lossy(&bytes).into_owned())
                }
                _ => Err(
                    "TypeError: expected str, bytes or os.PathLike object, not object".to_string(),
                ),
            }
        }
        _ => Err(format!(
            "TypeError: argument should be a str or an os.PathLike object where __fspath__ returns a str, not '{}'",
            value_type_name(value)
        )),
    }
}

fn cache_dir_text(raw: &str) -> String {
    let base = py_path_str(&expand_user(raw));
    let joined = join_text(&join_text(&base, ".zaku"), "depotcache");
    py_path_str(&joined)
}

// ------------------------------------------------------------------ sections and protobuf

fn sections(data: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    let total = data.len();
    while at + 8 <= total {
        let magic = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        let length =
            u32::from_le_bytes([data[at + 4], data[at + 5], data[at + 6], data[at + 7]]) as usize;
        at += 8;
        if magic == END_MAGIC {
            break;
        }
        if length > total - at {
            break;
        }
        if matches!(magic, PAYLOAD_MAGIC | METADATA_MAGIC | SIGNATURE_MAGIC) {
            out.push((magic, data[at..at + length].to_vec()));
        }
        at += length;
    }
    out
}

fn has_magic_impl(raw: &[u8]) -> bool {
    if raw.starts_with(b"PK") {
        return true;
    }
    sections(raw)
        .iter()
        .any(|(magic, _)| *magic == PAYLOAD_MAGIC)
}

fn cdn_varint(data: &[u8], mut at: usize) -> (i128, usize) {
    let mut result: i128 = 0;
    let mut shift: u32 = 0;
    while at < data.len() && shift < 70 {
        let byte = data[at];
        at += 1;
        result |= i128::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return (result, at);
        }
        shift += 7;
    }
    (-1, at)
}

fn manifest_varint(data: &[u8], mut at: usize) -> (i128, usize) {
    let mut value: i128 = 0;
    let mut shift: u32 = 0;
    for _ in 0..10 {
        if at >= data.len() {
            return (-1, at);
        }
        let byte = data[at];
        at += 1;
        value |= i128::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return (value, at);
        }
        shift += 7;
    }
    (-1, at)
}

fn manifest_skip(data: &[u8], at: usize, wire: i128) -> i128 {
    match wire {
        0 => manifest_varint(data, at).1 as i128,
        1 => at as i128 + 8,
        5 => at as i128 + 4,
        2 => {
            let (length, next) = manifest_varint(data, at);
            if length < 0 {
                -1
            } else {
                next as i128 + length
            }
        }
        _ => -1,
    }
}

struct ManifestInfo {
    depot_id: i128,
    manifest_id: i128,
    filenames_encrypted: bool,
}

fn parse_metadata(meta: &[u8]) -> Option<ManifestInfo> {
    let mut info = ManifestInfo {
        depot_id: 0,
        manifest_id: 0,
        filenames_encrypted: false,
    };
    let mut at = 0usize;
    while at < meta.len() {
        let (tag, next) = manifest_varint(meta, at);
        at = next;
        if tag < 0 {
            return None;
        }
        let field = tag >> 3;
        let wire = tag & 0x07;
        if wire == 0 {
            let (value, next) = manifest_varint(meta, at);
            at = next;
            if value < 0 {
                return None;
            }
            match field {
                1 => info.depot_id = value,
                2 => info.manifest_id = value,
                4 => info.filenames_encrypted = value != 0,
                5 => {}
                _ => {}
            }
        } else {
            let next = manifest_skip(meta, at, wire);
            if next < 0 {
                return None;
            }
            at = next as usize;
        }
    }
    Some(info)
}

fn log_msg(level: &str, message: &str) {
    use std::io::Write;
    let prefix = match level {
        "warn" => "  !!",
        "error" => "  XX",
        _ => "  ..",
    };
    let mut stderr = std::io::stderr().lock();
    let _ = writeln!(stderr, "{prefix} {message}");
    let _ = stderr.flush();
}

fn unwrap_zip_impl(raw: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let cursor = std::io::Cursor::new(raw);
    let mut archive = match zip::ZipArchive::new(cursor) {
        Ok(archive) => archive,
        Err(_) => return Ok(None),
    };
    let mut names: Vec<(String, String)> = Vec::new();
    for index in 0..archive.len() {
        let entry = match archive.by_index(index) {
            Ok(entry) => entry,
            Err(_) => return Ok(None),
        };
        if entry.is_dir() {
            continue;
        }
        let name = match entry.name() {
            Ok(name) => name.to_string(),
            Err(_) => return Ok(None),
        };
        if name.ends_with('/') {
            continue;
        }
        let lower = name.to_lowercase();
        names.push((name, lower));
    }
    if names.is_empty() {
        return Ok(None);
    }
    names.sort_by(|a, b| {
        let a_manifest = a.1.ends_with(".manifest");
        let b_manifest = b.1.ends_with(".manifest");
        (!a_manifest)
            .cmp(&(!b_manifest))
            .then_with(|| a.0.cmp(&b.0))
    });
    let chosen = names[0].0.clone();
    let mut file = match archive.by_name(&chosen) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    let mut bytes = Vec::new();
    match std::io::Read::read_to_end(&mut file, &mut bytes) {
        Ok(_) => Ok(Some(bytes)),
        Err(_) => Ok(None),
    }
}

fn read_from_bytes_info(raw: &[u8]) -> Result<Option<ManifestInfo>, String> {
    if raw.len() < 8 {
        return Ok(None);
    }
    let inner = if raw.starts_with(b"PK") {
        match unwrap_zip_impl(raw)? {
            Some(value) => Some(value),
            None => {
                return Err("TypeError: object of type 'NoneType' has no len()'".to_string());
            }
        }
    } else {
        None
    };
    let bytes: &[u8] = inner.as_deref().unwrap_or(raw);
    for (magic, payload) in sections(bytes) {
        if magic != METADATA_MAGIC {
            continue;
        }
        return Ok(parse_metadata(&payload));
    }
    Ok(None)
}

fn manifest_is(raw: &[u8], depot_id: i64, manifest_id: i64) -> Result<bool, String> {
    let Some(info) = read_from_bytes_info(raw)? else {
        return Ok(false);
    };
    Ok(info.depot_id == i128::from(depot_id) && info.manifest_id == i128::from(manifest_id))
}

struct PbField {
    number: i128,
    wire: i128,
    value: PbValue,
}

enum PbValue {
    Varint(i128),
    Bytes(Vec<u8>),
}

fn protobuf_fields(data: &[u8]) -> Vec<PbField> {
    let mut out = Vec::new();
    let mut at = 0usize;
    let total = data.len();
    while at < total {
        let (key, next) = cdn_varint(data, at);
        at = next;
        if key < 0 {
            break;
        }
        let number = key >> 3;
        let wire = key & 7;
        if number == 0 {
            break;
        }
        if wire == 0 {
            let (value, next) = cdn_varint(data, at);
            at = next;
            if value < 0 {
                break;
            }
            out.push(PbField {
                number,
                wire,
                value: PbValue::Varint(value),
            });
        } else if wire == 1 {
            let end = (at + 8).min(total);
            out.push(PbField {
                number,
                wire,
                value: PbValue::Bytes(data[at..end].to_vec()),
            });
            at += 8;
        } else if wire == 2 {
            let (length, next) = cdn_varint(data, at);
            at = next;
            if length < 0 || at as i128 + length > total as i128 {
                break;
            }
            let end = at + length as usize;
            out.push(PbField {
                number,
                wire,
                value: PbValue::Bytes(data[at..end].to_vec()),
            });
            at = end;
        } else if wire == 5 {
            let end = (at + 4).min(total);
            out.push(PbField {
                number,
                wire,
                value: PbValue::Bytes(data[at..end].to_vec()),
            });
            at += 4;
        } else {
            break;
        }
    }
    out
}

fn read_chunk(raw: &[u8]) -> Option<ChunkOut> {
    let mut sha: Vec<u8> = Vec::new();
    let mut crc: Vec<u8> = Vec::new();
    let mut offset: u128 = 0;
    let mut size: u128 = 0;
    let mut compressed: u128 = 0;
    for field in protobuf_fields(raw) {
        match (field.number, field.wire, field.value) {
            (1, 2, PbValue::Bytes(value)) => sha = value,
            (2, 5, PbValue::Bytes(value)) => crc = value,
            (3, 0, PbValue::Varint(value)) => offset = value.max(0) as u128,
            (4, 0, PbValue::Varint(value)) => size = value.max(0) as u128,
            (5, 0, PbValue::Varint(value)) => compressed = value.max(0) as u128,
            _ => {}
        }
    }
    if sha.len() != 20 {
        return None;
    }
    Some(ChunkOut {
        sha,
        offset,
        crc,
        size,
        compressed,
    })
}

fn read_payload(
    payload: &[u8],
    key: Option<&[u8]>,
    filenames_encrypted: bool,
) -> Result<Vec<EntryOut>, String> {
    let mut entries: Vec<EntryOut> = Vec::new();
    for field in protobuf_fields(payload) {
        if field.number != 1 || field.wire != 2 {
            continue;
        }
        let PbValue::Bytes(value) = field.value else {
            continue;
        };
        let mut name = String::new();
        let mut size: u128 = 0;
        let mut flags: i128 = 0;
        let mut sha: Vec<u8> = Vec::new();
        let mut name_sha: Vec<u8> = Vec::new();
        let mut link = String::new();
        let mut chunks: Vec<ChunkOut> = Vec::new();
        let mut unreadable = false;
        for sub in protobuf_fields(&value) {
            match (sub.number, sub.wire, sub.value) {
                (1, 2, PbValue::Bytes(raw_name)) => {
                    if filenames_encrypted {
                        match decrypt_filename_impl(&raw_name, key.unwrap_or(&[])) {
                            Some(plain) => name = plain,
                            None => {
                                unreadable = true;
                                break;
                            }
                        }
                    } else {
                        name = String::from_utf8_lossy(&raw_name).into_owned();
                    }
                }
                (2, 0, PbValue::Varint(v)) => size = v.max(0) as u128,
                (3, 0, PbValue::Varint(v)) => flags = v,
                (4, 2, PbValue::Bytes(v)) => name_sha = v,
                (5, 2, PbValue::Bytes(v)) => sha = v,
                (7, 2, PbValue::Bytes(v)) => link = String::from_utf8_lossy(&v).into_owned(),
                (6, 2, PbValue::Bytes(v)) => {
                    if let Some(chunk) = read_chunk(&v) {
                        chunks.push(chunk);
                    }
                }
                _ => {}
            }
        }
        if unreadable {
            continue;
        }
        let mut name = name.replace('\\', "/");
        while name.starts_with('/') {
            name.remove(0);
        }
        if name.is_empty() || name.ends_with('/') || (flags as u128) & 0x800 != 0 {
            continue;
        }
        chunks.sort_by_key(|c| c.offset);
        let mut entry = EntryOut {
            path: name.clone(),
            size,
            sha,
            name_sha,
            chunks,
        };
        if !link.is_empty() {
            log_msg(
                "debug",
                &format!("{name} is a link to {link}; not downloading it"),
            );
            entry.size = 0;
            entry.chunks.clear();
        }
        if let Some(existing) = entries.iter_mut().find(|e| e.path == name) {
            *existing = entry;
        } else {
            entries.push(entry);
        }
    }
    Ok(entries)
}

fn parse_manifest_impl(raw: &[u8], key_hex: &str) -> Result<ManifestScan, String> {
    let key = key_from_hex_impl(key_hex);
    if raw.is_empty() {
        return Ok(ManifestScan {
            entries: Vec::new(),
            why: "no manifest bytes".to_string(),
        });
    }
    if !has_magic_impl(raw) {
        return Ok(ManifestScan {
            entries: Vec::new(),
            why: "these bytes are not a manifest".to_string(),
        });
    }
    let mut working: Vec<u8> = raw.to_vec();
    if working.starts_with(b"PK") {
        match unwrap_zip_impl(&working)? {
            Some(inner) if !inner.is_empty() => working = inner,
            _ => {
                return Ok(ManifestScan {
                    entries: Vec::new(),
                    why: "the zipped manifest could not be opened".to_string(),
                });
            }
        }
    }
    let mut payload: Vec<u8> = Vec::new();
    for (magic, body) in sections(&working) {
        if magic == PAYLOAD_MAGIC {
            payload = body;
            break;
        }
    }
    if payload.is_empty() {
        return Ok(ManifestScan {
            entries: Vec::new(),
            why: "the manifest holds no file listing".to_string(),
        });
    }
    if let Some(info) = read_from_bytes_info(&working)? {
        let entries = read_payload(&payload, key.as_deref(), info.filenames_encrypted)?;
        if !entries.is_empty() {
            return Ok(ManifestScan {
                entries,
                why: "manifest".to_string(),
            });
        }
        if info.filenames_encrypted {
            return Ok(ManifestScan {
                entries: Vec::new(),
                why: "the manifest says filenames are encrypted and none of them decoded; the depot key may be wrong".to_string(),
            });
        }
        return Ok(ManifestScan {
            entries: Vec::new(),
            why: "no files listed; the manifest may be malformed".to_string(),
        });
    }
    for encrypted in [false, true] {
        let entries = read_payload(&payload, key.as_deref(), encrypted)?;
        if !entries.is_empty() {
            return Ok(ManifestScan {
                entries,
                why: "manifest".to_string(),
            });
        }
    }
    Ok(ManifestScan {
        entries: Vec::new(),
        why: "no files listed; the key may be wrong".to_string(),
    })
}

// ------------------------------------------------------------------ compression

fn lzma_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    lzma_alone_decompress(data)
}

const LZMA_CORRUPT: &str = "lzma.LZMAError: Corrupt input data";

struct RangeDecoder<'a> {
    data: &'a [u8],
    pos: usize,
    range: u32,
    code: u32,
}

impl<'a> RangeDecoder<'a> {
    fn new(data: &'a [u8]) -> Result<Self, String> {
        if data.len() < 5 || data[0] != 0 {
            return Err(LZMA_CORRUPT.to_string());
        }
        let code = u32::from_be_bytes([data[1], data[2], data[3], data[4]]);
        Ok(Self {
            data,
            pos: 5,
            range: 0xFFFF_FFFF,
            code,
        })
    }

    fn next_byte(&mut self) -> Result<u8, String> {
        if self.pos < self.data.len() {
            let byte = self.data[self.pos];
            self.pos += 1;
            Ok(byte)
        } else {
            Err(LZMA_CORRUPT.to_string())
        }
    }

    fn normalize(&mut self) -> Result<(), String> {
        if self.range < 0x0100_0000 {
            self.range = self.range.wrapping_shl(8);
            let byte = self.next_byte()? as u32;
            self.code = self.code.wrapping_shl(8) | byte;
        }
        Ok(())
    }

    fn bit(&mut self, prob: &mut u16) -> Result<u32, String> {
        let bound = (self.range >> 11).wrapping_mul(*prob as u32);
        let bit = if self.code < bound {
            self.range = bound;
            *prob += ((2048 - *prob as u32) >> 5) as u16;
            0
        } else {
            self.range = self.range.wrapping_sub(bound);
            self.code = self.code.wrapping_sub(bound);
            *prob -= *prob >> 5;
            1
        };
        self.normalize()?;
        Ok(bit)
    }

    fn direct_bits(&mut self, count: u32) -> Result<u32, String> {
        let mut result = 0u32;
        for _ in 0..count {
            self.range >>= 1;
            if self.code >= self.range {
                self.code = self.code.wrapping_sub(self.range);
                result = (result << 1) | 1;
            } else {
                result <<= 1;
            }
            self.normalize()?;
        }
        Ok(result)
    }
}

fn lzma_bit_tree(probs: &mut [u16], rd: &mut RangeDecoder, bits: u32) -> Result<u32, String> {
    let mut model = 1usize;
    for _ in 0..bits {
        let bit = rd.bit(&mut probs[model])? as usize;
        model = (model << 1) | bit;
    }
    Ok((model - (1 << bits)) as u32)
}

fn lzma_bit_tree_rev(probs: &mut [u16], rd: &mut RangeDecoder, bits: u32) -> Result<u32, String> {
    let mut model = 1usize;
    let mut result = 0u32;
    for index in 0..bits {
        let bit = rd.bit(&mut probs[model])?;
        model = (model << 1) | bit as usize;
        result |= bit << index;
    }
    Ok(result)
}

struct LenCoder {
    choice: [u16; 2],
    low: Vec<u16>,
    mid: Vec<u16>,
    high: [u16; 256],
}

impl LenCoder {
    fn new() -> Self {
        Self {
            choice: [1024, 1024],
            low: vec![1024; 16 * 8],
            mid: vec![1024; 16 * 8],
            high: [1024; 256],
        }
    }

    fn decode(&mut self, rd: &mut RangeDecoder, pos_state: usize) -> Result<u32, String> {
        if rd.bit(&mut self.choice[0])? == 0 {
            return lzma_bit_tree(&mut self.low[pos_state * 8..pos_state * 8 + 8], rd, 3);
        }
        if rd.bit(&mut self.choice[1])? == 0 {
            return Ok(8 + lzma_bit_tree(&mut self.mid[pos_state * 8..pos_state * 8 + 8], rd, 3)?);
        }
        Ok(16 + lzma_bit_tree(&mut self.high, rd, 8)?)
    }
}

struct LzmaProbs {
    is_match: Vec<u16>,
    is_rep: [u16; 12],
    is_rep_g0: [u16; 12],
    is_rep_g1: [u16; 12],
    is_rep_g2: [u16; 12],
    is_rep0_long: Vec<u16>,
    pos_slot: Vec<u16>,
    pos_decoders: Vec<u16>,
    pos_align: [u16; 16],
    len: LenCoder,
    rep_len: LenCoder,
    literals: Vec<u16>,
}

fn lzma_alone_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 13 {
        return Err(LZMA_CORRUPT.to_string());
    }
    let prop = data[0];
    if prop >= 225 {
        return Err(LZMA_CORRUPT.to_string());
    }
    let lc = (prop % 9) as usize;
    let rem = prop / 9;
    let lp = (rem % 5) as usize;
    let pb = (rem / 5) as usize;
    if pb > 4 || lc > 8 || lp > 4 {
        return Err(LZMA_CORRUPT.to_string());
    }
    let size_raw = u64::from_le_bytes([
        data[5], data[6], data[7], data[8], data[9], data[10], data[11], data[12],
    ]);
    let mut rd = RangeDecoder::new(&data[13..])?;
    let mut probs = LzmaProbs {
        is_match: vec![1024; 12 * 16],
        is_rep: [1024; 12],
        is_rep_g0: [1024; 12],
        is_rep_g1: [1024; 12],
        is_rep_g2: [1024; 12],
        is_rep0_long: vec![1024; 12 * 16],
        pos_slot: vec![1024; 4 * 64],
        pos_decoders: vec![1024; 114],
        pos_align: [1024; 16],
        len: LenCoder::new(),
        rep_len: LenCoder::new(),
        literals: vec![1024; 0x300usize << (lc + lp)],
    };
    let pos_mask = (1usize << pb) - 1;
    let lp_mask = (1usize << lp) - 1;
    let mut out: Vec<u8> = Vec::new();
    let mut state = 0usize;
    let mut rep = [0usize; 4];
    let mut prev_byte: u8 = 0;
    loop {
        if size_raw != u64::MAX && out.len() as u64 >= size_raw {
            break;
        }
        let pos_state = out.len() & pos_mask;
        let is_match = rd.bit(&mut probs.is_match[state * 16 + pos_state])?;
        if is_match == 0 {
            let lit_state = ((out.len() & lp_mask) << lc) + ((prev_byte as usize) >> (8 - lc));
            let base = lit_state * 0x300;
            let mut symbol = 1usize;
            if state >= 7 && rep[0] < out.len() {
                let mut match_byte = out[out.len() - rep[0] - 1];
                loop {
                    let match_bit = ((match_byte >> 7) & 1) as usize;
                    match_byte <<= 1;
                    let index = base + ((1 + match_bit) << 8) + symbol;
                    let bit = rd.bit(&mut probs.literals[index])? as usize;
                    symbol = (symbol << 1) | bit;
                    if match_bit != bit || symbol >= 0x100 {
                        break;
                    }
                }
            }
            while symbol < 0x100 {
                let bit = rd.bit(&mut probs.literals[base + symbol])? as usize;
                symbol = (symbol << 1) | bit;
            }
            let byte = (symbol & 0xFF) as u8;
            out.push(byte);
            prev_byte = byte;
            state = if state < 4 {
                0
            } else if state < 10 {
                state - 3
            } else {
                state - 6
            };
            continue;
        }
        let is_rep = rd.bit(&mut probs.is_rep[state])?;
        let len: usize;
        if is_rep == 0 {
            rep[3] = rep[2];
            rep[2] = rep[1];
            rep[1] = rep[0];
            state = if state < 7 { 7 } else { 10 };
            len = probs.len.decode(&mut rd, pos_state)? as usize + 2;
            let len_state = (len - 2).min(3);
            let pos_slot = lzma_bit_tree(
                &mut probs.pos_slot[len_state * 64..len_state * 64 + 64],
                &mut rd,
                6,
            )?;
            let dist = if pos_slot < 4 {
                pos_slot as usize
            } else {
                let num_direct = (pos_slot >> 1) - 1;
                let mut candidate = ((2 | (pos_slot & 1)) << num_direct) as usize;
                if pos_slot < 14 {
                    let base_index = candidate - pos_slot as usize;
                    candidate += lzma_bit_tree_rev(
                        &mut probs.pos_decoders[base_index..],
                        &mut rd,
                        num_direct,
                    )? as usize;
                } else {
                    candidate += (rd.direct_bits(num_direct - 4)? as usize) << 4;
                    candidate += lzma_bit_tree_rev(&mut probs.pos_align, &mut rd, 4)? as usize;
                    if candidate == 0xFFFF_FFFF {
                        break;
                    }
                }
                candidate
            };
            rep[0] = dist;
        } else {
            if rd.bit(&mut probs.is_rep_g0[state])? == 0 {
                if rd.bit(&mut probs.is_rep0_long[state * 16 + pos_state])? == 0 {
                    state = if state < 7 { 9 } else { 11 };
                    if rep[0] >= out.len() {
                        return Err(LZMA_CORRUPT.to_string());
                    }
                    let byte = out[out.len() - rep[0] - 1];
                    out.push(byte);
                    prev_byte = byte;
                    continue;
                }
            } else {
                let dist;
                if rd.bit(&mut probs.is_rep_g1[state])? == 0 {
                    dist = rep[1];
                } else {
                    if rd.bit(&mut probs.is_rep_g2[state])? == 0 {
                        dist = rep[2];
                    } else {
                        dist = rep[3];
                        rep[3] = rep[2];
                    }
                    rep[2] = rep[1];
                }
                rep[1] = rep[0];
                rep[0] = dist;
            }
            state = if state < 7 { 8 } else { 11 };
            len = probs.rep_len.decode(&mut rd, pos_state)? as usize + 2;
        }
        if rep[0] >= out.len() {
            return Err(LZMA_CORRUPT.to_string());
        }
        for _ in 0..len {
            let byte = out[out.len() - rep[0] - 1];
            out.push(byte);
            prev_byte = byte;
        }
    }
    Ok(out)
}

fn zstd_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder =
        zstd::stream::read::Decoder::new(data).map_err(|err| format!("cdn._CryptoError: {err}"))?;
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|err| format!("cdn._CryptoError: {err}"))?;
    Ok(out)
}

pub fn decompress(data: Vec<u8>) -> Result<Vec<u8>, String> {
    if data.starts_with(LZMA_MAGIC) && data.get(3..5) == Some(VZ) {
        return lzma_decompress(&data[5..]);
    }
    if data.starts_with(ZSTD_MAGIC) && data.get(3..5) == Some(VSZ) {
        return zstd_decompress(&data[5..]);
    }
    if data.starts_with(VZ) {
        return lzma_decompress(&data[2..]);
    }
    Ok(data)
}

// ------------------------------------------------------------------ AES

struct AesTables {
    sbox: [u8; 256],
    inv_sbox: [u8; 256],
    mul: Vec<[u8; 256]>,
}

fn xtime(value: u8) -> u8 {
    if value & 0x80 != 0 {
        (value << 1) ^ 0x1B
    } else {
        value << 1
    }
}

fn rotl8(value: u8, count: u32) -> u8 {
    value.rotate_left(count)
}

fn aes_multiply(mut a: u8, mut b: u8) -> u8 {
    let mut result: u8 = 0;
    while b != 0 {
        if b & 1 != 0 {
            result ^= a;
        }
        b >>= 1;
        a = xtime(a);
    }
    result
}

fn aes_tables() -> &'static AesTables {
    static TABLES: OnceLock<AesTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut mul = Vec::with_capacity(256);
        for a in 0..=255u8 {
            let mut powers = [0u8; 8];
            powers[0] = a;
            for slot in 1..8 {
                powers[slot] = xtime(powers[slot - 1]);
            }
            let mut row = [0u8; 256];
            for b in 1..=255u8 {
                let mut value = 0u8;
                let mut remaining = b;
                let mut bit = 0;
                while remaining != 0 {
                    if remaining & 1 != 0 {
                        value ^= powers[bit];
                    }
                    remaining >>= 1;
                    bit += 1;
                }
                row[b as usize] = value;
            }
            mul.push(row);
        }
        let mut sbox = [0u8; 256];
        for index in 0..=255usize {
            if index == 0 {
                sbox[0] = 0x63;
                continue;
            }
            for candidate in 1..=255u8 {
                if aes_multiply(index as u8, candidate) == 1 {
                    let q = candidate;
                    sbox[index] = q ^ rotl8(q, 1) ^ rotl8(q, 2) ^ rotl8(q, 3) ^ rotl8(q, 4) ^ 0x63;
                    break;
                }
            }
        }
        let mut inv_sbox = [0u8; 256];
        for (index, value) in sbox.iter().enumerate() {
            inv_sbox[*value as usize] = index as u8;
        }
        AesTables {
            sbox,
            inv_sbox,
            mul,
        }
    })
}

const INV_SHIFT: [usize; 16] = [0, 13, 10, 7, 4, 1, 14, 11, 8, 5, 2, 15, 12, 9, 6, 3];
const RCON: [u8; 15] = [
    0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1B, 0x36, 0x6C, 0xD8, 0xAB, 0x4D, 0x9A,
];
// Keep the forward shift too so INV_SHIFT is derived as in the original; the constant above is
// that derivation and the table is checked in the unit tests.

fn expand_key(key: &[u8]) -> [[u8; 16]; 15] {
    let tables = aes_tables();
    let mut words: Vec<[u8; 4]> = Vec::with_capacity(60);
    for chunk in key.chunks(4).take(8) {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        words.push(word);
    }
    while words.len() < 8 {
        words.push([0u8; 4]);
    }
    for i in 8..60usize {
        let mut temp = words[i - 1];
        if i % 8 == 0 {
            temp = [temp[1], temp[2], temp[3], temp[0]];
            for b in &mut temp {
                *b = tables.sbox[*b as usize];
            }
            temp[0] ^= RCON[i / 8 - 1];
        } else if i % 8 == 4 {
            for b in &mut temp {
                *b = tables.sbox[*b as usize];
            }
        }
        let prev = words[i - 8];
        let mut next = [0u8; 4];
        for j in 0..4 {
            next[j] = prev[j] ^ temp[j];
        }
        words.push(next);
    }
    let mut keys = [[0u8; 16]; 15];
    for (round, key_slot) in keys.iter_mut().enumerate() {
        for word in 0..4 {
            key_slot[word * 4..word * 4 + 4].copy_from_slice(&words[round * 4 + word]);
        }
    }
    keys
}

fn inv_mix_columns(state: &[u8; 16], mul: &[[u8; 256]]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for col in 0..4 {
        let a = [
            state[col * 4],
            state[col * 4 + 1],
            state[col * 4 + 2],
            state[col * 4 + 3],
        ];
        out[col * 4] = mul[a[0] as usize][14]
            ^ mul[a[1] as usize][11]
            ^ mul[a[2] as usize][13]
            ^ mul[a[3] as usize][9];
        out[col * 4 + 1] = mul[a[0] as usize][9]
            ^ mul[a[1] as usize][14]
            ^ mul[a[2] as usize][11]
            ^ mul[a[3] as usize][13];
        out[col * 4 + 2] = mul[a[0] as usize][13]
            ^ mul[a[1] as usize][9]
            ^ mul[a[2] as usize][14]
            ^ mul[a[3] as usize][11];
        out[col * 4 + 3] = mul[a[0] as usize][11]
            ^ mul[a[1] as usize][13]
            ^ mul[a[2] as usize][9]
            ^ mul[a[3] as usize][14];
    }
    out
}

fn aes_decrypt_cipher(data: &[u8], key: &[u8], iv: &[u8]) -> Result<Vec<u8>, String> {
    if !data.len().is_multiple_of(16) {
        return Err(format!(
            "ciphertext is {} bytes, not a multiple of 16",
            data.len()
        ));
    }
    if !iv.is_empty() && iv.len() != 16 {
        return Err(format!("an IV is 16 bytes; this one is {}", iv.len()));
    }
    let tables = aes_tables();
    let keys = expand_key(key);
    let mut out = Vec::with_capacity(data.len());
    let cbc = !iv.is_empty();
    let mut previous: Vec<u8> = if cbc { iv.to_vec() } else { Vec::new() };
    for block in data.chunks(16) {
        let mut state = [0u8; 16];
        for i in 0..16 {
            state[i] = block[i] ^ keys[14][i];
        }
        for round in (0..=13usize).rev() {
            let mut shifted = [0u8; 16];
            for (j, source) in INV_SHIFT.iter().enumerate() {
                shifted[j] = state[*source];
            }
            for b in &mut shifted {
                *b = tables.inv_sbox[*b as usize];
            }
            for i in 0..16 {
                shifted[i] ^= keys[round][i];
            }
            if round != 0 {
                state = inv_mix_columns(&shifted, &tables.mul);
            } else {
                state = shifted;
            }
        }
        if cbc {
            for i in 0..16 {
                out.push(state[i] ^ previous[i]);
            }
            previous = block.to_vec();
        } else {
            out.extend_from_slice(&state);
        }
    }
    Ok(out)
}

pub fn aes_decrypt(
    data: Vec<u8>,
    key: Vec<u8>,
    iv: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, String> {
    if key.len() != 32 {
        return Ok(None);
    }
    let iv = iv.unwrap_or_default();
    if !iv.is_empty() && iv.len() != 16 {
        log_msg(
            "warn",
            &format!("an AES IV is 16 bytes; this one is {}", iv.len()),
        );
        return Ok(None);
    }
    match aes_decrypt_cipher(&data, &key, &iv) {
        Ok(out) => Ok(Some(out)),
        Err(message) => {
            log_msg("warn", &format!("AES decryption failed: {message}"));
            Ok(None)
        }
    }
}

// ------------------------------------------------------------------ helpers

pub fn unpad(data: Vec<u8>) -> Result<Option<Vec<u8>>, String> {
    let Some(&pad) = data.last() else {
        return Ok(None);
    };
    if !(1..=16).contains(&pad) || usize::from(pad) > data.len() {
        return Ok(None);
    }
    if data[data.len() - usize::from(pad)..] != vec![pad; usize::from(pad)] {
        return Ok(None);
    }
    Ok(Some(data[..data.len() - usize::from(pad)].to_vec()))
}

fn key_from_hex_impl(value: &str) -> Option<Vec<u8>> {
    let text = py_strip(value);
    if text.chars().count() != 64 {
        return None;
    }
    let mut digits: Vec<u8> = Vec::new();
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{0b}' | '\u{0c}') {
            continue;
        }
        let digit = ch.to_digit(16)?;
        digits.push(digit as u8);
    }
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(digits.len() / 2);
    for pair in digits.chunks(2) {
        out.push((pair[0] << 4) | pair[1]);
    }
    Some(out)
}

pub fn key_from_hex(value: String) -> Result<Option<Vec<u8>>, String> {
    Ok(key_from_hex_impl(&value))
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut sextets: Vec<u8> = Vec::new();
    let mut padding = 0usize;
    for b in text.bytes() {
        if let Some(v) = val(b) {
            if padding > 0 {
                return None;
            }
            sextets.push(v);
        } else if b == b'=' {
            padding += 1;
            if padding > 2 {
                return None;
            }
        }
    }
    if sextets.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 4 <= sextets.len() {
        let n = (u32::from(sextets[i]) << 18)
            | (u32::from(sextets[i + 1]) << 12)
            | (u32::from(sextets[i + 2]) << 6)
            | u32::from(sextets[i + 3]);
        out.push((n >> 16) as u8);
        out.push((n >> 8) as u8);
        out.push(n as u8);
        i += 4;
    }
    let rest = sextets.len() - i;
    if rest == 2 {
        let n = (u32::from(sextets[i]) << 6) | u32::from(sextets[i + 1]);
        out.push((n >> 4) as u8);
    } else if rest == 3 {
        let n = (u32::from(sextets[i]) << 12)
            | (u32::from(sextets[i + 1]) << 6)
            | u32::from(sextets[i + 2]);
        out.push((n >> 10) as u8);
        out.push((n >> 2) as u8);
    }
    Some(out)
}

fn decrypt_filename_impl(blob: &[u8], key: &[u8]) -> Option<String> {
    if key.is_empty() || key.len() != 32 {
        return None;
    }
    let mut text = String::new();
    for ch in blob.iter().copied() {
        if ch.is_ascii() {
            let c = ch as char;
            if !c.is_whitespace() && !matches!(c, '\u{1c}'..='\u{1f}') {
                text.push(c);
            }
        }
    }
    let raw = base64_decode(&text)?;
    if raw.len() < 32 {
        return None;
    }
    let iv = aes_decrypt_cipher(&raw[..16], key, &[]).ok()?;
    if iv.is_empty() {
        return None;
    }
    let plain = aes_decrypt_cipher(&raw[16..], key, &iv[..16]).ok()?;
    let unpadded = unpad(plain).ok()??;
    let cut = match unpadded.iter().position(|b| *b == 0) {
        Some(index) => &unpadded[..index],
        None => &unpadded[..],
    };
    String::from_utf8(cut.to_vec()).ok()
}

pub fn decrypt_filename(blob: Vec<u8>, key: Vec<u8>) -> Result<Option<String>, String> {
    Ok(decrypt_filename_impl(&blob, &key))
}

pub fn parse_retry_after(value: Option<String>, cap: Option<i64>) -> Result<i64, String> {
    let Some(value) = value else {
        return Ok(0);
    };
    if value.is_empty() {
        return Ok(0);
    }
    let text = py_strip(&value);
    if !py_isdigit(text) {
        return Ok(0);
    }
    let cap = cap.unwrap_or(RETRY_AFTER_CAP);
    if text.is_ascii() {
        if let Ok(number) = text.parse::<i64>() {
            return Ok(number.min(cap));
        }
        let small = text.parse::<i128>();
        return Ok(match small {
            Ok(number) => number.min(i128::from(cap)) as i64,
            Err(_) => cap,
        });
    }
    let mut digits = String::with_capacity(text.len());
    for ch in text.chars() {
        match py_decimal_digit(ch) {
            Some(value) => digits.push(char::from(b'0' + value)),
            None => {
                return Err(format!(
                    "ValueError: invalid literal for int() with base 10: {}",
                    py_repr_str(text)
                ));
            }
        }
    }
    if let Ok(number) = digits.parse::<i64>() {
        return Ok(number.min(cap));
    }
    let small = digits.parse::<i128>();
    Ok(match small {
        Ok(number) => number.min(i128::from(cap)) as i64,
        Err(_) => cap,
    })
}

// ------------------------------------------------------------------ transport

fn urllib_unwrap(url: &str) -> String {
    let mut text = py_strip(url).to_string();
    if text.starts_with('<') && text.ends_with('>') && text.len() >= 2 {
        text = py_strip(&text[1..text.len() - 1]).to_string();
    }
    if let Some(rest) = text.strip_prefix("URL:") {
        text = py_strip(rest).to_string();
    }
    text
}

fn urllib_request_type(text: &str) -> Result<String, String> {
    let (base, tag) = match text.rfind('#') {
        Some(index) => (&text[..index], Some(&text[index + 1..])),
        None => (text, None),
    };
    let scheme = match base.find(':') {
        Some(colon) if colon > 0 && !base[..colon].contains('/') => Some(&base[..colon]),
        _ => None,
    };
    match scheme {
        Some(value) => Ok(value.to_lowercase()),
        None => {
            let full = match tag {
                Some(value) => format!("{base}#{value}"),
                None => base.to_string(),
            };
            Err(format!(
                "ValueError: unknown url type: {}",
                py_repr_str(&full)
            ))
        }
    }
}

fn prepare_headers(headers: Option<Value>) -> Result<Vec<(String, Value)>, String> {
    let Some(value) = headers else {
        return Ok(Vec::new());
    };
    if !is_truthy(&value) {
        return Ok(Vec::new());
    }
    let mapping = match &value {
        Value::Object(o) => {
            if o.len() == 1 {
                if let Some(Value::Object(inner)) = o.get("$object") {
                    // A marker-shaped Python dict crossed under `$object`.
                    inner.clone()
                } else {
                    o.clone()
                }
            } else {
                o.clone()
            }
        }
        _ => {
            return Err(format!(
                "TypeError: '{}' object is not a mapping",
                value_type_name(&value)
            ));
        }
    };
    let mut out = Vec::new();
    for (k, v) in mapping {
        out.push((k, v));
    }
    Ok(out)
}

fn http_transport(
    url: &str,
    timeout: i64,
    headers: &[(String, Value)],
    retry_after: bool,
) -> Result<Option<Vec<u8>>, String> {
    use std::collections::BTreeMap;
    use std::time::Duration;
    let request_url = urllib_unwrap(url);
    urllib_request_type(&request_url)?;
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout.max(1) as u64)))
        .http_status_as_error(false)
        .tls_config(tls)
        .build();
    let agent: ureq::Agent = config.into();
    let mut request_headers: BTreeMap<String, String> = BTreeMap::new();
    request_headers.insert("user-agent".to_string(), USER_AGENT.to_string());
    for (key, value) in headers {
        let text = match value {
            Value::String(text) => text.clone(),
            Value::Null => "None".to_string(),
            other => other.to_string(),
        };
        request_headers.insert(key.to_ascii_lowercase(), text);
    }
    let mut waited = false;
    loop {
        let mut request = agent.get(request_url.as_str());
        for (key, value) in &request_headers {
            request = request.header(key.as_str(), value.as_str());
        }
        match request.call() {
            Ok(mut response) => {
                let status = response.status().as_u16();
                if status == 404 || status == 410 {
                    log_msg("note", &format!("{url} -> HTTP {status}"));
                    return Ok(Some(Vec::new()));
                }
                if !(200..300).contains(&status) {
                    if retry_after && !waited && status == 429 {
                        let header = response
                            .headers()
                            .get("Retry-After")
                            .and_then(|value| value.to_str().ok())
                            .map(|value| value.to_string());
                        let wait = parse_retry_after(header, None)?;
                        if wait > 0 {
                            waited = true;
                            log_msg(
                                "note",
                                &format!("{url} -> HTTP 429, waiting {wait}s as it asked"),
                            );
                            std::thread::sleep(Duration::from_secs(wait as u64));
                            continue;
                        }
                    }
                    log_msg("warn", &format!("{url} -> HTTP {status}"));
                    return Ok(None);
                }
                match response.body_mut().read_to_vec() {
                    Ok(bytes) => return Ok(Some(bytes)),
                    Err(err) => {
                        log_msg("warn", &format!("{url} -> {err}"));
                        return Ok(None);
                    }
                }
            }
            Err(err) => {
                log_msg("warn", &format!("{url} -> {err}"));
                return Ok(None);
            }
        }
    }
}

pub fn http_get(
    url: String,
    timeout: Option<i64>,
    headers: Option<Value>,
    retry_after: bool,
) -> Result<Option<Vec<u8>>, String> {
    let headers = prepare_headers(headers)?;
    let timeout = timeout.unwrap_or(MIRROR_TIMEOUT);
    http_transport(&url, timeout, &headers, retry_after)
}

// ------------------------------------------------------------------ formats

/// `str.format` for the three named fields the mirrors use.
fn py_format_mirror(template: &str, depot: i64, manifest: i64, app: i64) -> Result<String, String> {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '{' {
            if i + 1 < chars.len() && chars[i + 1] == '{' {
                out.push('{');
                i += 2;
                continue;
            }
            let start = i + 1;
            let Some(rel_end) = chars[start..].iter().position(|c| *c == '}') else {
                return Err("ValueError: Single '{' encountered in format string".to_string());
            };
            let end = start + rel_end;
            let mut field: String = chars[start..end].iter().collect();
            i = end + 1;
            if let Some(bang) = field.rfind('!') {
                // conversion: !r/!s/!a apply to the value; only string conversion of ints matters
                let conv = field[bang + 1..].to_string();
                if !matches!(conv.as_str(), "r" | "s" | "a") {
                    return Err(format!("ValueError: Unknown conversion specifier {conv}"));
                }
                field = field[..bang].to_string();
            }
            let field = match field.rfind(':') {
                Some(colon) => field[..colon].to_string(),
                None => field,
            };
            if field.is_empty() || field.chars().all(|c| c.is_ascii_digit()) {
                return Err(
                    "IndexError: Replacement index 0 out of range for positional args tuple"
                        .to_string(),
                );
            }
            if field.contains('.') || field.contains('[') {
                return Err(format!("AttributeError: format field {field}"));
            }
            let value = match field.as_str() {
                "depot" => depot,
                "manifest" => manifest,
                "app" => app,
                other => return Err(format!("KeyError: {other}")),
            };
            out.push_str(&value.to_string());
        } else if ch == '}' {
            if i + 1 < chars.len() && chars[i + 1] == '}' {
                out.push('}');
                i += 2;
                continue;
            }
            return Err("ValueError: Single '}' encountered in format string".to_string());
        } else {
            out.push(ch);
            i += 1;
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ cache and manifest I/O

pub fn cache_dir(out: Value) -> Result<PathBuf, String> {
    let raw = path_arg(&out)?;
    Ok(PathBuf::from(cache_dir_text(&raw)))
}

pub fn manifest_name(depot_id: i64, manifest_id: i64) -> Result<String, String> {
    Ok(format!("{depot_id}_{manifest_id}.manifest"))
}

pub fn has_magic(raw: Vec<u8>) -> Result<bool, String> {
    Ok(has_magic_impl(&raw))
}

fn cached_manifest_impl(
    out: &Value,
    depot_id: i64,
    manifest_id: i64,
) -> Result<Option<Vec<u8>>, String> {
    if !is_truthy(out) {
        return Ok(None);
    }
    let base = path_arg(out)?;
    let dir = PathBuf::from(cache_dir_text(&base));
    let cached = dir.join(format!("{depot_id}_{manifest_id}.manifest"));
    if !cached.is_file() {
        return Ok(None);
    }
    let Ok(raw) = fs::read(&cached) else {
        return Ok(None);
    };
    if raw.is_empty() {
        return Ok(None);
    }
    if !manifest_is(&raw, depot_id, manifest_id)? {
        let name = cached
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        log_msg(
            "warn",
            &format!("{name} in the cache does not match; refetching"),
        );
        return Ok(None);
    }
    Ok(Some(raw))
}

pub fn cached_manifest(
    out: Value,
    depot_id: i64,
    manifest_id: i64,
) -> Result<Option<Vec<u8>>, String> {
    cached_manifest_impl(&out, depot_id, manifest_id)
}

fn cache_manifest_impl(
    out: &Value,
    depot_id: i64,
    manifest_id: i64,
    raw: &[u8],
) -> Result<Option<PathBuf>, String> {
    let base = path_arg(out)?;
    let dir = cache_dir_text(&base);
    let target_text = py_path_str(&join_text(
        &dir,
        &format!("{depot_id}_{manifest_id}.manifest"),
    ));
    let target = PathBuf::from(&target_text);
    let temp_text = match target_text.rfind('.') {
        Some(index) if !target_text[index..].contains(['\\', '/']) => {
            format!("{}.part", &target_text[..index])
        }
        _ => format!("{target_text}.part"),
    };
    let temp = PathBuf::from(temp_text);
    let result = (|| -> std::io::Result<()> {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&temp, raw)?;
        fs::rename(&temp, &target)?;
        Ok(())
    })();
    if let Err(err) = result {
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        log_msg("warn", &format!("could not cache {name}: {err}"));
        return Ok(None);
    }
    Ok(Some(target))
}

pub fn cache_manifest(
    out: Value,
    depot_id: i64,
    manifest_id: i64,
    raw: Vec<u8>,
) -> Result<Option<PathBuf>, String> {
    cache_manifest_impl(&out, depot_id, manifest_id, &raw)
}

fn tuple_out(raw: Option<Vec<u8>>, source: String) -> Value {
    let first = match raw {
        Some(bytes) => json!({"$bytes": bytes}),
        None => Value::Null,
    };
    json!({"$tuple": [first, source]})
}

fn fetch_manifest_impl(
    depot_id: i64,
    manifest_id: i64,
    out: &Value,
    mirrors: Option<Vec<String>>,
    cache: bool,
    outcome: &mut Option<Vec<String>>,
    app_id: i64,
) -> Result<Value, String> {
    if cache
        && is_truthy(out)
        && let Some(cached) = cached_manifest_impl(out, depot_id, manifest_id)?
    {
        let dir = cache_dir(out.clone())?;
        let source = format!(
            "cache {}/{depot_id}_{manifest_id}.manifest",
            dir.to_string_lossy()
        );
        return Ok(tuple_out(Some(cached), source));
    }
    let templates: Vec<String> = match mirrors {
        Some(list) => list,
        None => DEFAULT_MIRRORS.iter().map(|s| (*s).to_string()).collect(),
    };
    let mut incomplete = false;
    let mut tried = false;
    for template in templates {
        if template.contains("{app}") && app_id == 0 {
            continue;
        }
        tried = true;
        let url = py_format_mirror(&template, depot_id, manifest_id, app_id)?;
        let body = http_get(url.clone(), Some(MIRROR_TIMEOUT), None, false)?;
        let Some(body) = body else {
            incomplete = true;
            continue;
        };
        if body.is_empty() {
            continue;
        }
        if !has_magic_impl(&body) {
            log_msg(
                "warn",
                &format!(
                    "{url} returned {} bytes that are not a manifest",
                    body.len()
                ),
            );
            continue;
        }
        if !manifest_is(&body, depot_id, manifest_id)? {
            log_msg(
                "warn",
                &format!("{url} returned a manifest for a different build; not using it"),
            );
            continue;
        }
        log_msg(
            "note",
            &format!(
                "manifest {depot_id}/{manifest_id} from {url} ({} bytes)",
                body.len()
            ),
        );
        if cache && is_truthy(out) {
            cache_manifest_impl(out, depot_id, manifest_id, &body)?;
        }
        return Ok(tuple_out(Some(body), url));
    }
    if !tried {
        return Ok(tuple_out(None, String::new()));
    }
    if let Some(list) = outcome {
        list.push(
            if incomplete {
                MIRROR_FAILED
            } else {
                MIRROR_MISSING
            }
            .to_string(),
        );
    }
    if incomplete {
        log_msg(
            "warn",
            &format!("a source did not answer for depot {depot_id} manifest {manifest_id}"),
        );
    } else {
        log_msg(
            "warn",
            &format!("no source had a manifest for depot {depot_id} manifest {manifest_id}"),
        );
    }
    Ok(tuple_out(None, String::new()))
}

pub fn fetch_manifest(
    depot_id: i64,
    manifest_id: i64,
    out: Value,
    mirrors: Option<Vec<String>>,
    cache: bool,
    outcome: &mut Option<Vec<String>>,
    app_id: i64,
) -> Result<Value, String> {
    fetch_manifest_impl(depot_id, manifest_id, &out, mirrors, cache, outcome, app_id)
}

pub fn parse_manifest(raw: Vec<u8>, key_hex: String) -> Result<ManifestScan, String> {
    parse_manifest_impl(&raw, &key_hex)
}

// ------------------------------------------------------------------ census

fn value_as_i128(value: &Value) -> Option<i128> {
    match value {
        Value::Number(n) => n
            .as_i64()
            .map(i128::from)
            .or_else(|| n.as_u64().map(i128::from))
            .or_else(|| n.as_f64().map(|f| f as i128)),
        Value::Object(o) => o
            .get("$int")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<i128>().ok()),
        _ => None,
    }
}

fn bytes_from_value(value: Option<&Value>) -> Vec<u8> {
    match value {
        Some(Value::Object(o)) => match o.get("$bytes") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|b| b.as_u64())
                .map(|b| b as u8)
                .collect(),
            _ => Vec::new(),
        },
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|b| b.as_u64())
            .map(|b| b as u8)
            .collect(),
        Some(Value::String(s)) => s.as_bytes().to_vec(),
        _ => Vec::new(),
    }
}

fn entry_size_sha(entry: &Value) -> Result<(i128, Vec<u8>), String> {
    let type_name = match entry {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    };
    let Value::Object(o) = entry else {
        return Err(format!(
            "AttributeError: '{type_name}' object has no attribute 'size'"
        ));
    };
    let Some(Value::String(class_name)) = o.get("$object") else {
        return Err(format!(
            "AttributeError: '{type_name}' object has no attribute 'size'"
        ));
    };
    if o.len() != 2 {
        return Err(format!(
            "AttributeError: '{type_name}' object has no attribute 'size'"
        ));
    }
    let Some(Value::Object(attrs)) = o.get("attrs") else {
        return Err(format!(
            "AttributeError: '{type_name}' object has no attribute 'size'"
        ));
    };
    let Some(size_value) = attrs.get("size") else {
        return Err(format!(
            "AttributeError: '{class_name}' object has no attribute 'size'"
        ));
    };
    let size = value_as_i128(size_value).unwrap_or(0);
    let sha = bytes_from_value(attrs.get("sha"));
    Ok((size, sha))
}

fn sha_placeholder(sha: &[u8]) -> bool {
    sha.is_empty() || sha.iter().all(|b| *b == 0)
}

struct Sha1 {
    h: [u32; 5],
    length: u64,
    buffer: [u8; 64],
    used: usize,
}

impl Sha1 {
    fn new() -> Self {
        Sha1 {
            h: [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0],
            length: 0,
            buffer: [0u8; 64],
            used: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.length = self.length.wrapping_add(data.len() as u64);
        let mut index = 0usize;
        while index < data.len() {
            let take = (64 - self.used).min(data.len() - index);
            self.buffer[self.used..self.used + take].copy_from_slice(&data[index..index + take]);
            self.used += take;
            index += take;
            if self.used == 64 {
                let block = self.buffer;
                self.process(&block);
                self.used = 0;
            }
        }
    }

    fn process(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let mut a = self.h[0];
        let mut b = self.h[1];
        let mut c = self.h[2];
        let mut d = self.h[3];
        let mut e = self.h[4];
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
    }

    fn finalize(mut self) -> [u8; 20] {
        let bit_length = self.length.wrapping_mul(8);
        self.buffer[self.used] = 0x80;
        self.used += 1;
        if self.used > 56 {
            for b in &mut self.buffer[self.used..] {
                *b = 0;
            }
            let block = self.buffer;
            self.process(&block);
            self.used = 0;
        }
        for b in &mut self.buffer[self.used..56] {
            *b = 0;
        }
        self.buffer[56..64].copy_from_slice(&bit_length.to_be_bytes());
        let block = self.buffer;
        self.process(&block);
        let mut out = [0u8; 20];
        for (i, value) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&value.to_be_bytes());
        }
        out
    }
}

fn verify_file(target: &Path, size: i128, sha: &[u8]) -> bool {
    let meta = match fs::metadata(target) {
        Ok(meta) => meta,
        Err(_) => return false,
    };
    if !meta.is_file() {
        return false;
    }
    if size < 0 || meta.len() != size as u64 {
        return false;
    }
    if sha.is_empty() {
        return false;
    }
    let Ok(mut file) = fs::File::open(target) else {
        return false;
    };
    let mut digest = Sha1::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => digest.update(&buffer[..n]),
            Err(_) => return false,
        }
    }
    digest.finalize().as_slice() == sha
}

fn is_dir(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false)
}

fn is_file(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
}

fn census_entry_impl(target: &Path, size: i128, sha: &[u8], verify: bool) -> String {
    if size == 0 {
        let placeholder = sha_placeholder(sha);
        if is_dir(target) {
            return "ok".to_string();
        }
        if is_file(target) {
            match fs::metadata(target) {
                Ok(meta) => {
                    if meta.len() == 0 {
                        if !verify || placeholder {
                            return "ok".to_string();
                        }
                        return if verify_file(target, size, sha) {
                            "ok".to_string()
                        } else {
                            "wrong".to_string()
                        };
                    }
                }
                Err(_) => return "missing".to_string(),
            }
        }
        if placeholder {
            let parent = match target.parent() {
                Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
                _ => PathBuf::from("."),
            };
            if is_dir(&parent) {
                return "empty-absent".to_string();
            }
        }
        return "missing".to_string();
    }
    let meta = match fs::metadata(target) {
        Ok(meta) => meta,
        Err(_) => return "missing".to_string(),
    };
    if !meta.is_file() || size < 0 || meta.len() != size as u64 {
        return "missing".to_string();
    }
    if !verify {
        return "ok".to_string();
    }
    if verify_file(target, size, sha) {
        "ok".to_string()
    } else {
        "wrong".to_string()
    }
}

pub fn census_entry(target: PathBuf, entry: Value, verify: bool) -> Result<String, String> {
    let (size, sha) = entry_size_sha(&entry)?;
    Ok(census_entry_impl(&target, size, &sha, verify))
}

fn split_last_component(text: &str) -> Option<(String, String)> {
    let path = Path::new(text);
    let name = path.file_name()?.to_string_lossy().into_owned();
    let parent = path.parent()?;
    let parent_text = parent.to_string_lossy().into_owned();
    if parent_text.is_empty() {
        Some((std::path::MAIN_SEPARATOR.to_string(), name))
    } else {
        Some((parent_text, name))
    }
}

fn resolve_abs(text: &str) -> String {
    let normalized = py_path_str(text);
    let absolute = if Path::new(&normalized).is_absolute() {
        normalized
    } else {
        let cwd = std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        py_path_str(&join_text(&py_path_str(&cwd), &normalized))
    };
    let mut probe = absolute.clone();
    let mut suffix: Vec<String> = Vec::new();
    loop {
        if let Ok(canon) = fs::canonicalize(&probe) {
            let canon_text = canon.to_string_lossy().replace("\\\\?\\", "");
            let mut out = py_path_str(&canon_text);
            for part in suffix.iter().rev() {
                out = join_text(&out, part);
            }
            return py_path_str(&out);
        }
        let Some((parent, name)) = split_last_component(&probe) else {
            return absolute;
        };
        if parent == probe {
            return absolute;
        }
        suffix.push(name);
        probe = parent;
    }
}

fn safe_target(dest: &str, relative: &str) -> Option<PathBuf> {
    let name_full = relative.replace('\\', "/");
    let name = py_strip(&name_full);
    if name.is_empty() || name.ends_with('/') {
        return None;
    }
    if name.starts_with('/') || name.starts_with("../") || name.contains("/../") {
        log_msg(
            "warn",
            &format!(
                "refusing manifest path {}: it writes outside the destination",
                py_repr_str(relative)
            ),
        );
        return None;
    }
    if name.split('/').any(|part| part == "..") {
        log_msg(
            "warn",
            &format!(
                "refusing manifest path {}: it writes outside the destination",
                py_repr_str(relative)
            ),
        );
        return None;
    }
    let char_count = name.chars().count();
    if char_count > 2 && name.chars().nth(1) == Some(':') {
        log_msg(
            "warn",
            &format!(
                "refusing manifest path {}: it names a drive",
                py_repr_str(relative)
            ),
        );
        return None;
    }
    let dest_norm = py_path_str(dest);
    let target_text = py_path_str(&join_text(&dest_norm, name));
    let resolved_dest = resolve_abs(&dest_norm);
    let resolved_target = resolve_abs(&target_text);
    #[cfg(windows)]
    let (dest_cmp, target_cmp) = (
        resolved_dest.replace('/', "\\").to_lowercase(),
        resolved_target.replace('/', "\\").to_lowercase(),
    );
    #[cfg(not(windows))]
    let (dest_cmp, target_cmp) = (resolved_dest.clone(), resolved_target.clone());
    let inside = if dest_cmp.ends_with(['\\', '/']) {
        target_cmp.starts_with(&dest_cmp)
    } else {
        target_cmp == dest_cmp
            || target_cmp.starts_with(&format!("{dest_cmp}{}", std::path::MAIN_SEPARATOR))
    };
    if !inside {
        log_msg(
            "warn",
            &format!(
                "refusing manifest path {}: it escapes the destination",
                py_repr_str(relative)
            ),
        );
        return None;
    }
    Some(PathBuf::from(target_text))
}

fn read_manifest_local(
    depot_id: i64,
    manifest_id: i64,
    key_hex: &str,
    out: &Value,
) -> Result<(Vec<EntryOut>, String), String> {
    let mut raw: Vec<u8> = Vec::new();
    let mut source = String::new();
    let base = path_arg(out)?;
    let root = py_path_str(&expand_user(&base));
    let local = PathBuf::from(py_path_str(&join_text(
        &root,
        &format!("{depot_id}_{manifest_id}.manifest"),
    )));
    if local.is_file() {
        match fs::read(&local) {
            Ok(body) => {
                raw = body;
                source = format!(
                    "sidecar {}",
                    local
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                );
            }
            Err(_) => raw = Vec::new(),
        }
    }
    if raw.is_empty() {
        let mut outcome: Option<Vec<String>> = None;
        let out_value = Value::String(root);
        let fetched = fetch_manifest_impl(
            depot_id,
            manifest_id,
            &out_value,
            None,
            true,
            &mut outcome,
            0,
        )?;
        if let Some(Value::Array(items)) = fetched.get("$tuple") {
            raw = items
                .first()
                .and_then(|v| v.get("$bytes"))
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|b| b.as_u64())
                        .map(|b| b as u8)
                        .collect()
                })
                .unwrap_or_default();
            source = items
                .get(1)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
        }
    }
    if raw.is_empty() {
        return Ok((
            Vec::new(),
            format!("no manifest for depot {depot_id} manifest {manifest_id}"),
        ));
    }
    let scan = parse_manifest_impl(&raw, key_hex)?;
    if scan.entries.is_empty() {
        return Ok((Vec::new(), scan.why));
    }
    Ok((scan.entries, source))
}

pub fn tally(
    depot_id: i64,
    manifest_id: i64,
    key_hex: String,
    dest: Value,
    out: Value,
    verify: bool,
) -> Result<Value, String> {
    let dest_raw = path_arg(&dest)?;
    let dest_text = py_path_str(&expand_user(&dest_raw));
    let root_text = if is_truthy(&out) {
        py_path_str(&expand_user(&path_arg(&out)?))
    } else {
        parent_text(&dest_text)
    };
    let root_value = Value::String(root_text);
    let (entries, source) = read_manifest_local(depot_id, manifest_id, &key_hex, &root_value)?;
    let mut ordered: Vec<&EntryOut> = entries.iter().collect();
    ordered.sort_by(|a, b| a.path.cmp(&b.path));
    let expected = ordered.len();
    let expected_bytes: u128 = ordered
        .iter()
        .map(|e| e.size)
        .fold(0, |a, b| a.saturating_add(b));
    let mut files: i64 = 0;
    let mut verified: i64 = 0;
    let mut bytes: u128 = 0;
    let mut wrong: Vec<Value> = Vec::new();
    let mut missing: Vec<Value> = Vec::new();
    let mut unsafe_paths: Vec<Value> = Vec::new();
    let mut empty_absent: Vec<Value> = Vec::new();
    for entry in ordered {
        let Some(target) = safe_target(&dest_text, &entry.path) else {
            unsafe_paths.push(Value::String(entry.path.clone()));
            continue;
        };
        let state = census_entry_impl(
            &target,
            entry.size.min(i128::MAX as u128) as i128,
            &entry.sha,
            verify,
        );
        if state == "missing" {
            missing.push(Value::String(entry.path.clone()));
            continue;
        }
        if state == "empty-absent" {
            empty_absent.push(Value::String(entry.path.clone()));
        }
        files += 1;
        bytes = bytes.saturating_add(entry.size);
        if verify {
            if state == "ok" {
                verified += 1;
            } else if state == "wrong" {
                wrong.push(Value::String(entry.path.clone()));
            }
        }
    }
    let complete = missing.is_empty() && wrong.is_empty() && files == expected as i64;
    let mut result = Map::new();
    result.insert("depot".to_string(), json!(depot_id));
    result.insert("manifest".to_string(), json!(manifest_id));
    result.insert("dir".to_string(), Value::String(dest_text));
    result.insert("source".to_string(), Value::String(source));
    result.insert("files".to_string(), json!(files));
    result.insert("verified".to_string(), json!(verified));
    result.insert("expected".to_string(), json!(expected));
    result.insert("bytes".to_string(), int_value(bytes));
    result.insert("expected_bytes".to_string(), int_value(expected_bytes));
    result.insert("wrong".to_string(), Value::Array(wrong));
    result.insert("missing".to_string(), Value::Array(missing));
    result.insert("unsafe".to_string(), Value::Array(unsafe_paths));
    result.insert("empty_absent".to_string(), Value::Array(empty_absent));
    result.insert("complete".to_string(), Value::Bool(complete));
    Ok(Value::Object(result))
}

pub fn inspect(
    depot_id: i64,
    manifest_id: i64,
    key_hex: String,
    out: Value,
) -> Result<Value, String> {
    let root_text = if let Value::String(s) = &out {
        py_path_str(&expand_user(s))
    } else {
        py_path_str(&expand_user(&path_arg(&out)?))
    };
    let root_value = Value::String(root_text);
    let (entries, source) = read_manifest_local(depot_id, manifest_id, &key_hex, &root_value)?;
    let mut names: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
    names.sort();
    let bytes: u128 = entries
        .iter()
        .map(|e| e.size)
        .fold(0, |a, b| a.saturating_add(b));
    let sample: Vec<Value> = names.iter().take(20).cloned().map(Value::String).collect();
    let mut result = Map::new();
    result.insert("depot".to_string(), json!(depot_id));
    result.insert("manifest".to_string(), json!(manifest_id));
    result.insert("source".to_string(), Value::String(source));
    result.insert("files".to_string(), json!(entries.len()));
    result.insert("bytes".to_string(), int_value(bytes));
    result.insert("sample".to_string(), Value::Array(sample));
    Ok(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpads() {
        assert_eq!(unpad(vec![1, 2, 3, 1]).unwrap(), Some(vec![1, 2, 3]));
        assert_eq!(unpad(vec![1, 2, 3, 0]).unwrap(), None);
        assert_eq!(unpad(vec![]).unwrap(), None);
    }

    #[test]
    fn checks_keys() {
        let key = key_from_hex(
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f".to_string(),
        )
        .unwrap();
        assert_eq!(key.unwrap().len(), 32);
        assert_eq!(key_from_hex("zz".to_string()).unwrap(), None);
    }

    #[test]
    fn decrypts_aes_vector() {
        let key = key_from_hex(
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f".to_string(),
        )
        .unwrap()
        .unwrap();
        let cipher = key_from_hex("8ea2b7ca516745bfeafc49904b496089".to_string()).unwrap();
        // key_from_hex requires 64 hex chars, so decode the vector bytes directly.
        let ciphertext = [
            0x8e, 0xa2, 0xb7, 0xca, 0x51, 0x67, 0x45, 0xbf, 0xea, 0xfc, 0x49, 0x90, 0x4b, 0x49,
            0x60, 0x89,
        ];
        assert!(cipher.is_none());
        let out = aes_decrypt(ciphertext.to_vec(), key, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            out,
            vec![
                0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
                0xee, 0xff
            ]
        );
    }

    #[test]
    fn parses_retry_and_paths() {
        assert_eq!(
            parse_retry_after(Some(" 12 ".to_string()), None).unwrap(),
            5
        );
        assert_eq!(
            parse_retry_after(Some("3".to_string()), Some(10)).unwrap(),
            3
        );
        assert_eq!(parse_retry_after(None, None).unwrap(), 0);
        assert_eq!(
            cache_dir(Value::String("".to_string())).unwrap(),
            PathBuf::from(py_path_str(".zaku\\depotcache"))
        );
    }

    #[test]
    fn hashes_sha1() {
        let mut digest = Sha1::new();
        digest.update(b"hello");
        let out = digest.finalize();
        assert_eq!(
            out,
            [
                0xaa, 0xf4, 0xc6, 0x1d, 0xdc, 0xc5, 0xe8, 0xa2, 0xda, 0xbe, 0xde, 0x0f, 0x3b, 0x48,
                0x2c, 0xd9, 0xae, 0xa9, 0x43, 0x4d
            ]
        );
    }
}
