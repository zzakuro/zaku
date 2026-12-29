//! The Rust port of `fixapply.py`: apply a per-game fix zip to a game
//! directory, one-way and recorded.

#![forbid(unsafe_code)]

mod pinned;

use flate2::read::DeflateDecoder;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

const APPLIED: &str = "applied";
const DRY_RUN: &str = "would";
const FAILED_STATE: &str = "failed";
const STEAM_API_NAMES: [&str; 4] = [
    "steam_api64.dll",
    "steam_api.dll",
    "steamclient64.dll",
    "steamclient.dll",
];

fn type_name(value: &Value) -> String {
    match value {
        Value::Null => "NoneType".into(),
        Value::Bool(_) => "bool".into(),
        Value::Number(n) if n.is_f64() => "float".into(),
        Value::Number(_) => "int".into(),
        Value::String(_) => "str".into(),
        Value::Array(_) => "list".into(),
        Value::Object(map) => {
            if let Some(name) = map.get("$object").and_then(Value::as_str) {
                return name.to_string();
            }
            if map.contains_key("$path") && map.len() == 1 {
                return "pathlib.Path".into();
            }
            if map.contains_key("$tuple") && map.len() == 1 {
                return "tuple".into();
            }
            if map.contains_key("$set") && map.len() == 1 {
                return "set".into();
            }
            if map.contains_key("$bytes") && map.len() == 1 {
                return "bytes".into();
            }
            if map.contains_key("$float") && map.len() == 1 {
                return "float".into();
            }
            "dict".into()
        }
    }
}

fn missing_attr(value: &Value, attr: &str) -> String {
    format!(
        "AttributeError: '{}' object has no attribute '{}'",
        type_name(value),
        attr
    )
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => {
            if let Some(inner) = o.get("$object")
                && let Some(attrs) = inner.as_object()
            {
                !attrs.is_empty()
            } else {
                !o.is_empty()
            }
        }
    }
}

fn attrs_of(value: &Value) -> Option<Map<String, Value>> {
    let o = value.as_object()?;
    if o.get("$object").and_then(Value::as_str).is_some() {
        if let Some(Value::Object(attrs)) = o.get("attrs") {
            return Some(attrs.clone());
        }
        return Some(Map::new());
    }
    None
}

fn py_windows_path(raw: &str) -> String {
    let replaced = raw.replace('/', "\\");
    let (prefix, rest) = if let Some(rest) = replaced.strip_prefix("\\\\") {
        ("\\\\", rest)
    } else if let Some(rest) = replaced.strip_prefix('\\') {
        ("\\", rest)
    } else {
        ("", replaced.as_str())
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('\\') {
        if part.is_empty() || part == "." {
            continue;
        }
        parts.push(part);
    }
    if prefix == "\\\\" {
        return format!("\\\\{}", parts.join("\\"));
    }
    if parts.is_empty() {
        return if prefix.is_empty() {
            ".".into()
        } else {
            prefix.to_string()
        };
    }
    format!("{prefix}{}", parts.join("\\"))
}

#[allow(clippy::collapsible_if)]
fn expanduser(path: &str) -> String {
    if path == "~" || path.starts_with("~/") || path.starts_with("~\\") {
        if let Ok(home) = std::env::var("USERPROFILE") {
            let rest = path.trim_start_matches('~').trim_start_matches(['/', '\\']);
            if rest.is_empty() {
                return py_windows_path(&home);
            }
            return py_windows_path(&format!("{home}/{rest}"));
        }
    }
    path.to_string()
}

fn path_arg(value: &Value) -> Result<String, String> {
    match value {
        Value::String(s) => Ok(py_windows_path(s)),
        Value::Object(o) if o.len() == 1 => match o.get("$path") {
            Some(Value::String(s)) => Ok(py_windows_path(s)),
            _ => Err(format!(
                "TypeError: argument should be a str or an os.PathLike object where __fspath__ returns a str, not '{}'",
                type_name(value)
            )),
        },
        _ => Err(format!(
            "TypeError: argument should be a str or an os.PathLike object where __fspath__ returns a str, not '{}'",
            type_name(value)
        )),
    }
}

fn expanded_path_arg(value: &Value) -> Result<String, String> {
    Ok(expanduser(&path_arg(value)?))
}

fn str_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Object(o) if o.len() == 1 => match o.get("$path") {
            Some(Value::String(s)) => py_windows_path(s),
            _ => python_str(value),
        },
        other => python_str(other),
    }
}

fn value_repr(value: &Value) -> String {
    match value {
        Value::String(s) => py_repr(s),
        other => python_str(other),
    }
}

fn python_dict_str(map: &Map<String, Value>) -> String {
    let parts: Vec<String> = map
        .iter()
        .map(|(k, v)| format!("{}: {}", py_repr(k), value_repr(v)))
        .collect();
    format!("{{{}}}", parts.join(", "))
}

fn python_str(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(b) => {
            if *b {
                "True".into()
            } else {
                "False".into()
            }
        }
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(value_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(o) => {
            if let Some(Value::String(s)) = o.get("$path")
                && o.len() == 1
            {
                return py_windows_path(s);
            }
            if let Some(Value::String(s)) = o.get("$repr")
                && o.len() == 1
            {
                return s.clone();
            }
            python_dict_str(o)
        }
    }
}

fn is_unprintable(c: char) -> bool {
    let code = c as u32;
    matches!(code,
        0xad | 0x61c | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0xfeff | 0xfff9..=0xfffb | 0xe000..=0xf8ff | 0xfffe | 0xffff)
        || (0x1d173..=0x1d17a).contains(&code)
}

fn py_repr(s: &str) -> String {
    let has_single = s.contains('\'');
    let has_double = s.contains('"');
    let quote = if has_single && !has_double { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c if is_unprintable(c) => {
                if (c as u32) <= 0xffff {
                    out.push_str(&format!("\\u{:04x}", c as u32));
                } else {
                    out.push_str(&format!("\\U{:08x}", c as u32));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn float_marker() -> Value {
    json!({"$float": "0.0"})
}

#[allow(clippy::too_many_arguments)]
fn outcome_marker(
    game: &str,
    state: &str,
    ok: bool,
    fix_id: &str,
    title: &str,
    appid: i64,
    record: &str,
    written: &[String],
    added: i64,
    modified: i64,
    skipped: i64,
    detail: &str,
    reason: &str,
    log: &[String],
) -> Value {
    let mut o = Map::new();
    o.insert("game".into(), json!(game));
    o.insert("state".into(), json!(state));
    o.insert("ok".into(), json!(ok));
    o.insert("fix_id".into(), json!(fix_id));
    o.insert("title".into(), json!(title));
    o.insert("appid".into(), json!(appid));
    o.insert("record".into(), json!(record));
    o.insert("written".into(), json!(written));
    o.insert("added".into(), json!(added));
    o.insert("modified".into(), json!(modified));
    o.insert("skipped".into(), json!(skipped));
    o.insert("seconds".into(), float_marker());
    o.insert("detail".into(), json!(detail));
    o.insert("reason".into(), json!(reason));
    o.insert("log".into(), json!(log));
    json!({"$object": "Outcome", "attrs": Value::Object(o)})
}

fn zip_errno(path: &str) -> Option<String> {
    let chars: Vec<char> = path.chars().collect();
    let drive = chars.len() >= 2 && chars[1] == ':' && chars[0].is_ascii_alphabetic();
    let colons = chars.iter().filter(|c| **c == ':').count();
    let braces = chars.iter().any(|c| matches!(c, '{' | '}'));
    // One colon with a name after it in a path part is an alternate data stream (`ns:key.pa`),
    // which fails as missing; a trailing colon (`abc:`) or a second one (`aba:b:c`) is invalid.
    // A leading `X:` is a drive prefix, not an alternate stream (`x:`, `a:b:c`).
    let mut colon_bad = false;
    let mut start = 0;
    for end in 0..=chars.len() {
        let split = end == chars.len() || matches!(chars[end], '/' | '\\');
        if !split {
            continue;
        }
        let seg = &chars[start..end];
        let from = if start == 0 && seg.len() >= 2 && seg[0].is_ascii_alphabetic() && seg[1] == ':'
        {
            2
        } else {
            0
        };
        let rest = &seg[from..];
        let count = rest.iter().filter(|c| **c == ':').count();
        if count > 1 || (count == 1 && rest.last() == Some(&':')) {
            colon_bad = true;
            break;
        }
        start = end + 1;
    }
    let last_sep = chars.iter().rposition(|c| matches!(c, '/' | '\\'));
    let mut leaf_bad = false;
    let mut early_bad = false;
    for (i, c) in chars.iter().enumerate() {
        if (*c < ' ' && !drive) || matches!(c, '<' | '>' | '"' | '|') {
            if last_sep.is_some_and(|sep| i < sep) {
                early_bad = true;
            } else {
                leaf_bad = true;
            }
        }
    }
    // Windows checks the parent folder before an invalid leaf name, so a missing parent
    // reports No such file where an existing one reports Invalid argument.
    let parent_exists = Path::new(path)
        .parent()
        .is_none_or(|parent| parent.as_os_str().is_empty() || parent.is_dir());
    let bad = early_bad || colon_bad || (braces && colons >= 2) || (leaf_bad && parent_exists);
    if bad {
        return Some("Invalid argument".into());
    }
    None
}

fn open_zip_error(path: &str) -> Option<String> {
    let p = Path::new(path);
    if path == "\\" || path == "/" {
        return Some(format!(
            "[Errno 2] No such file or directory: {}",
            py_repr("\\")
        ));
    }
    if p.is_dir() {
        return Some(format!("[Errno 13] Permission denied: {}", py_repr(path)));
    }
    if let Some(why) = zip_errno(path) {
        return Some(format!("[Errno 22] {why}: {}", py_repr(path)));
    }
    if !p.exists() {
        return Some(format!(
            "[Errno 2] No such file or directory: {}",
            py_repr(path)
        ));
    }
    None
}

struct ZipEntry {
    name: String,
    flags: u16,
    method: u16,
    crc32: u32,
    compressed_size: u32,
    uncompressed_size: u32,
    external_attr: u32,
    local_offset: u32,
}

fn zip_entries(bytes: &[u8]) -> Result<Vec<ZipEntry>, String> {
    let bad = || "File is not a zip file".to_string();
    if bytes.len() < 22 {
        return Err(bad());
    }
    let start = bytes.len().saturating_sub(65557);
    let mut eocd = None;
    for i in (start..=bytes.len() - 4).rev() {
        if bytes[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd = Some(i);
            break;
        }
    }
    let eocd = eocd.ok_or_else(bad)?;
    let read_u16 = |i: usize| -> u16 { u16::from_le_bytes([bytes[i], bytes[i + 1]]) };
    let read_u32 = |i: usize| -> u32 {
        u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]])
    };
    if eocd + 22 > bytes.len() {
        return Err(bad());
    }
    let count = read_u16(eocd + 10) as usize;
    let mut offset = read_u32(eocd + 16) as usize;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if offset + 46 > bytes.len() || bytes[offset..offset + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err(bad());
        }
        let flags = read_u16(offset + 8);
        let method = read_u16(offset + 10);
        let crc32 = read_u32(offset + 16);
        let compressed_size = read_u32(offset + 20);
        let uncompressed_size = read_u32(offset + 24);
        let name_len = read_u16(offset + 28) as usize;
        let extra_len = read_u16(offset + 30) as usize;
        let comment_len = read_u16(offset + 32) as usize;
        let external_attr = read_u32(offset + 38);
        let local_offset = read_u32(offset + 42);
        let end = offset + 46 + name_len;
        if end > bytes.len() {
            return Err(bad());
        }
        let raw = &bytes[offset + 46..end];
        let name = if flags & 0x800 != 0 {
            String::from_utf8_lossy(raw).into_owned()
        } else {
            raw.iter()
                .map(|b| {
                    let ch = *b;
                    if ch < 0x80 {
                        ch as char
                    } else {
                        char::from_u32(u32::from(ch)).unwrap_or('?')
                    }
                })
                .collect()
        };
        entries.push(ZipEntry {
            name,
            flags,
            method,
            crc32,
            compressed_size,
            uncompressed_size,
            external_attr,
            local_offset,
        });
        offset = end + extra_len + comment_len;
    }
    Ok(entries)
}

fn python_filemode(mode: u32) -> String {
    let type_char = match mode & 0o170000 {
        0o040000 => 'd',
        0o020000 => 'c',
        0o060000 => 'b',
        0o100000 => '-',
        0o010000 => 'p',
        0o120000 => 'l',
        0o140000 => 's',
        _ => '?',
    };
    let mut out = String::new();
    out.push(type_char);
    let bits = [
        0o400, 0o200, 0o100, 0o040, 0o020, 0o010, 0o004, 0o002, 0o001,
    ];
    let plain = ['r', 'w', 'x', 'r', 'w', 'x', 'r', 'w', 'x'];
    for (index, (bit, plain_char)) in bits.iter().zip(plain).enumerate() {
        let set = mode & bit != 0;
        let ch = match index {
            2 if mode & 0o4000 != 0 => {
                if set {
                    's'
                } else {
                    'S'
                }
            }
            5 if mode & 0o2000 != 0 => {
                if set {
                    's'
                } else {
                    'S'
                }
            }
            8 if mode & 0o1000 != 0 => {
                if set {
                    't'
                } else {
                    'T'
                }
            }
            _ => {
                if set {
                    plain_char
                } else {
                    '-'
                }
            }
        };
        out.push(ch);
    }
    out
}

fn zip_compress_type(method: u16) -> String {
    match method {
        0 => "stored".into(),
        8 => "deflate".into(),
        12 => "bzip2".into(),
        14 => "lzma".into(),
        other => other.to_string(),
    }
}

fn zipinfo_repr(entry: &ZipEntry) -> String {
    let mode = python_filemode(entry.external_attr >> 16);
    format!(
        "<ZipInfo filename={} compress_type={} filemode={} file_size={} compress_size={}>",
        py_repr(&entry.name),
        zip_compress_type(entry.method),
        py_repr(&mode),
        entry.uncompressed_size,
        entry.compressed_size
    )
}

fn normalize_lexical(path: &str) -> String {
    let text = path.replace('/', "\\");
    let (prefix, rest) = if let Some(rest) = text.strip_prefix("\\\\") {
        let mut parts = rest.splitn(3, '\\');
        let server = parts.next().unwrap_or_default();
        let share = parts.next().unwrap_or_default();
        let tail = parts.next().unwrap_or_default();
        (format!("\\\\{server}\\{share}"), tail.to_string())
    } else if text.len() >= 2
        && text.as_bytes()[1] == b':'
        && text.as_bytes()[0].is_ascii_alphabetic()
    {
        (text[..2].to_string(), text[2..].to_string())
    } else if let Some(rest) = text.strip_prefix('\\') {
        ("\\".to_string(), rest.to_string())
    } else {
        (String::new(), text.clone())
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let body = parts.join("\\");
    if prefix.is_empty() {
        return if body.is_empty() { ".".into() } else { body };
    }
    format!("{prefix}\\{body}")
}

fn resolve_inside(root: &str, rel: &str) -> (String, String) {
    let rel_text = rel.replace('/', "\\");
    let root_norm = normalize_lexical(root);
    let joined = if (rel_text.len() >= 2
        && rel_text.as_bytes()[1] == b':'
        && rel_text.as_bytes()[0].is_ascii_alphabetic())
        || rel_text.starts_with("\\\\")
    {
        rel_text.clone()
    } else if rel_text.starts_with('\\') {
        let drive = if root_norm.len() >= 2 && root_norm.as_bytes()[1] == b':' {
            &root_norm[..2]
        } else {
            ""
        };
        format!("{drive}{rel_text}")
    } else {
        format!("{root_norm}\\{rel_text}")
    };
    let resolved = normalize_lexical(&joined);
    (root_norm, resolved)
}

fn is_inside(root_norm: &str, resolved: &str) -> bool {
    let root_lower = root_norm.to_lowercase();
    let resolved_lower = resolved.to_lowercase();
    resolved_lower == root_lower || resolved_lower.starts_with(&format!("{root_lower}\\"))
}

fn extract_zip_entry(bytes: &[u8], entry: &ZipEntry) -> Result<Vec<u8>, String> {
    if entry.flags & 1 != 0 {
        return Err(format!(
            "File {} is encrypted, password required for extraction",
            entry.name
        ));
    }
    let lo = entry.local_offset as usize;
    if lo + 30 > bytes.len() || bytes[lo..lo + 4] != [0x50, 0x4b, 0x03, 0x04] {
        return Err("Bad magic number for file header".into());
    }
    let name_len = u16::from_le_bytes([bytes[lo + 26], bytes[lo + 27]]) as usize;
    let extra_len = u16::from_le_bytes([bytes[lo + 28], bytes[lo + 29]]) as usize;
    let start = lo + 30 + name_len + extra_len;
    let end = start + entry.compressed_size as usize;
    if end > bytes.len() {
        return Err("File is not a zip file".into());
    }
    let raw = &bytes[start..end];
    let data = match entry.method {
        0 => raw.to_vec(),
        8 => {
            let mut out = Vec::new();
            DeflateDecoder::new(raw)
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?;
            out
        }
        other => {
            return Err(format!(
                "That compression method is not supported ({other})"
            ));
        }
    };
    if crc32fast::hash(&data) != entry.crc32 {
        return Err(format!("Bad CRC-32 for file '{}'", entry.name));
    }
    Ok(data)
}

struct MemberRecord {
    relative_path: String,
    target: String,
    action: String,
    zip_index: usize,
    info_repr: String,
}

fn plan_members(
    root: &str,
    archive_display: &str,
    archive_key: &Value,
) -> Result<Vec<MemberRecord>, String> {
    let root_path = Path::new(root);
    if !root_path.is_dir() {
        return Err(format!(
            "fixapply.Refused: {root} is not a directory, so there is no game to apply a fix to"
        ));
    }
    let is_path = matches!(archive_key, Value::String(_))
        || matches!(archive_key, Value::Object(o) if o.len() == 1 && o.contains_key("$path"));
    if !is_path {
        return Err(missing_attr(archive_key, "seek"));
    }
    if let Some(message) = open_zip_error(archive_display) {
        return Err(format!(
            "fixapply.Refused: {archive_display} is not a zip this can read: {message}"
        ));
    }
    let bytes = std::fs::read(archive_display).map_err(|e| {
        format!("fixapply.Refused: {archive_display} is not a zip this can read: {e}")
    })?;
    let entries = zip_entries(&bytes).map_err(|e| {
        format!("fixapply.Refused: {archive_display} is not a zip this can read: {e}")
    })?;
    let mut out = Vec::new();
    for (zip_index, entry) in entries.iter().enumerate() {
        let name = entry.name.clone();
        if name.ends_with('/') {
            continue;
        }
        let rel = name.replace('\\', "/");
        let (root_norm, target) = resolve_inside(root, &rel);
        if !is_inside(&root_norm, &target) {
            return Err(format!(
                "fixapply.Refused: refusing to write a fix entry ({name}): {rel} is not inside {root}, and resolves to {target}. This tool writes only inside the game directory it was given, so it will not write there."
            ));
        }
        let action = if Path::new(&target).exists() {
            "modified"
        } else {
            "added"
        };
        out.push(MemberRecord {
            relative_path: rel,
            target,
            action: action.to_string(),
            zip_index,
            info_repr: zipinfo_repr(entry),
        });
    }
    if out.is_empty() {
        return Err(format!(
            "fixapply.Refused: {archive_display} holds no files -- only directory entries, which extract to nothing"
        ));
    }
    Ok(out)
}

fn member_marker(m: &MemberRecord) -> Value {
    let mut attrs = Map::new();
    attrs.insert(
        "info".into(),
        json!({"$repr": "ZipInfo", "text": m.info_repr}),
    );
    attrs.insert("relative_path".into(), json!(m.relative_path));
    attrs.insert("target".into(), json!({"$path": m.target}));
    attrs.insert("action".into(), json!(m.action));
    json!({"$object": "Member", "attrs": Value::Object(attrs)})
}

/// Port of `plan` (`fixapply.py:160`).
pub fn plan(game_dir: Value, archive: Value) -> Result<Value, String> {
    let root = path_arg(&game_dir)?;
    let display = if matches!(&archive, Value::String(_)) {
        archive.as_str().unwrap_or_default().to_string()
    } else if let Value::Object(o) = &archive
        && o.len() == 1
        && o.contains_key("$path")
    {
        path_arg(&archive)?
    } else {
        String::new()
    };
    let members = plan_members(&root, &display, &archive)?;
    Ok(Value::Array(members.iter().map(member_marker).collect()))
}

/// Port of `steam_api_members` (`fixapply.py:219`).
pub fn steam_api_members(members: Vec<Value>) -> Result<Vec<String>, String> {
    let mut found: Vec<String> = Vec::new();
    for member in &members {
        let attrs = attrs_of(member).ok_or_else(|| missing_attr(member, "relative_path"))?;
        let relative = match attrs.get("relative_path") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => return Err(missing_attr(other, "lower")),
            None => return Err(missing_attr(member, "relative_path")),
        };
        let slash = relative.replace('\\', "/");
        let name = slash.rsplit('/').next().unwrap_or_default().to_lowercase();
        if STEAM_API_NAMES.contains(&name.as_str()) {
            found.push(relative);
        }
    }
    Ok(found)
}

fn lua_strip_comments(text: &str) -> String {
    let mut out = String::new();
    let mut in_long = false;
    let mut quote = '\0';
    for raw_line in text.split_inclusive('\n') {
        let mut line: &str = raw_line;
        if in_long {
            match line.find("]]") {
                Some(end) => {
                    line = &line[end + 2..];
                    in_long = false;
                }
                None => continue,
            }
        }
        let chars: Vec<char> = line.chars().collect();
        let mut at = 0;
        while at < chars.len() {
            let ch = chars[at];
            if quote != '\0' {
                out.push(ch);
                if ch == '\\' && at + 1 < chars.len() {
                    out.push(chars[at + 1]);
                    at += 2;
                    continue;
                }
                if ch == quote {
                    quote = '\0';
                }
            } else if ch == '"' || ch == '\'' {
                quote = ch;
                out.push(ch);
            } else if ch == '-' && chars.get(at + 1) == Some(&'-') {
                if chars.get(at + 2) == Some(&'[') && chars.get(at + 3) == Some(&'[') {
                    in_long = true;
                    break;
                }
                break;
            } else {
                out.push(ch);
            }
            at += 1;
        }
    }
    out
}

fn lua_number(token: &str) -> Option<i128> {
    let text = token.trim();
    let digits = text.strip_prefix('-').unwrap_or(text);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        text.parse::<i128>().ok()
    } else {
        None
    }
}

fn lua_argument(token: &str) -> Option<i128> {
    let text = token.trim();
    if text.is_empty() || text == "nil" {
        return None;
    }
    let bytes = text.as_bytes();
    if bytes.len() >= 2
        && (bytes[0] == b'"' || bytes[0] == b'\'')
        && bytes[bytes.len() - 1] == bytes[0]
    {
        let inner = &text[1..text.len() - 1];
        if !inner.as_bytes().contains(&bytes[0]) {
            return lua_number(inner);
        }
        return None;
    }
    lua_number(text)
}

fn lua_arguments(raw: &str) -> Vec<Option<i128>> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    let mut quote = '\0';
    for ch in raw.chars() {
        if quote != '\0' {
            current.push(ch);
            if ch == quote {
                quote = '\0';
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = ch;
            current.push(ch);
            continue;
        }
        if "([{".contains(ch) {
            depth += 1;
        } else if ")]}".contains(ch) {
            depth -= 1;
        }
        if ch == ',' && depth == 0 {
            out.push(lua_argument(&current));
            current.clear();
            continue;
        }
        current.push(ch);
    }
    out.push(lua_argument(&current));
    out
}

fn lua_depot_pins(path: &Path) -> Option<Vec<(i128, i128)>> {
    let text = std::fs::read_to_string(path).ok()?;
    let clean = lua_strip_comments(&text);
    let bytes = clean.as_bytes();
    let mut depots = std::collections::BTreeMap::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let name = &clean[start..i];
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'(' {
                let args_start = j + 1;
                let mut k = args_start;
                while k < bytes.len() && bytes[k] != b')' && bytes[k] != b'(' {
                    k += 1;
                }
                if k < bytes.len() && bytes[k] == b')' {
                    if name == "setManifestid" {
                        let args = lua_arguments(&clean[args_start..k]);
                        let depot = args.first().copied().flatten().unwrap_or(0);
                        let manifest = args.get(1).copied().flatten().unwrap_or(0);
                        if depot > 0 && manifest > 0 {
                            depots.insert(depot, manifest);
                        }
                    }
                    i = k + 1;
                }
            }
            continue;
        }
        i += 1;
    }
    Some(depots.into_iter().collect())
}

fn build_int_field(value: Option<&Value>) -> Option<i128> {
    match value {
        None | Some(Value::Null) => Some(0),
        Some(Value::Bool(b)) => Some(i128::from(*b)),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(i128::from)
            .or_else(|| n.as_u64().map(i128::from)),
        Some(Value::String(s)) => s.trim().parse::<i128>().ok(),
        _ => None,
    }
}

fn parse_depot_row(line: &str) -> Option<(i128, i128)> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let d0 = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == d0 || i >= bytes.len() || !bytes[i].is_ascii_whitespace() {
        return None;
    }
    let depot = line[d0..i].parse::<i128>().ok()?;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let m0 = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i - m0 < 6 {
        return None;
    }
    let manifest = line[m0..i].parse::<i128>().ok()?;
    Some((depot, manifest))
}

fn read_build_record(game: &Path) -> Option<(i128, Vec<(i128, i128)>)> {
    let json_path = game.join(".zaku").join("build.json");
    if json_path.is_file()
        && let Ok(text) = std::fs::read_to_string(&json_path)
        && let Ok(Value::Object(raw)) = serde_json::from_str::<Value>(&text)
        && !raw.get("depots").is_none_or(Value::is_null)
        && let Some(appid) = build_int_field(raw.get("appid"))
    {
        let mut rows: Vec<(i128, i128)> = Vec::new();
        let mut fits = true;
        if let Some(Value::Array(depots)) = raw.get("depots") {
            for entry in depots {
                if let Value::Object(item) = entry {
                    match (
                        build_int_field(item.get("depot")),
                        build_int_field(item.get("manifest")),
                    ) {
                        (Some(depot), Some(manifest)) => rows.push((depot, manifest)),
                        _ => {
                            fits = false;
                            break;
                        }
                    }
                }
            }
        }
        if fits {
            let pinned = rows
                .into_iter()
                .filter(|(depot, manifest)| *depot != 0 && *manifest != 0)
                .collect();
            return Some((appid, pinned));
        }
    }
    let text_path = game.join("Zakuinfo.txt");
    if !text_path.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&text_path).ok()?;
    let mut appid: i128 = 0;
    let mut rows: Vec<(i128, i128)> = Vec::new();
    for line in text.lines() {
        let stripped = line.trim();
        if let Some(rest) = stripped.strip_prefix("App id ") {
            let value = rest.trim();
            if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
                appid = value.parse::<i128>().unwrap_or(0);
            }
        }
        if let Some(row) = parse_depot_row(line) {
            rows.push(row);
        }
    }
    if rows.is_empty() && appid == 0 {
        return None;
    }
    let pinned = rows
        .into_iter()
        .filter(|(depot, manifest)| *depot != 0 && *manifest != 0)
        .collect();
    Some((appid, pinned))
}

/// Port of `build_mismatch` (`fixapply.py:323`).
pub fn build_mismatch(archive: Value, game_dir: Value, for_lua: Value) -> Result<String, String> {
    let game = expanded_path_arg(&game_dir)?;
    let record = read_build_record(Path::new(&game));
    let pinned = record
        .as_ref()
        .map(|(_, rows)| rows.clone())
        .unwrap_or_default();
    if pinned.is_empty() {
        return Ok(String::new());
    }
    let ours: Vec<i128> = pinned.iter().map(|(_, manifest)| *manifest).collect();
    let held: Vec<String> = pinned
        .iter()
        .map(|(depot, manifest)| format!("depot {depot} manifest {manifest}"))
        .collect();
    let names: Vec<String> = record
        .as_ref()
        .map(|(appid, _)| vec![format!("{appid}.lua")])
        .unwrap_or_default();
    let archive_path = PathBuf::from(expanded_path_arg(&archive)?);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if truthy(&for_lua) {
        candidates.push(PathBuf::from(expanded_path_arg(&for_lua)?));
    }
    if let Some(parent) = archive_path.parent() {
        for name in &names {
            candidates.push(parent.join(name));
        }
    }
    let game_path = Path::new(&game);
    for name in &names {
        candidates.push(game_path.join(name));
    }
    let mut globbed: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(game_path) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("lua"))
            {
                globbed.push(path);
            }
        }
    }
    globbed.sort_by(|a, b| {
        a.to_string_lossy()
            .to_lowercase()
            .cmp(&b.to_string_lossy().to_lowercase())
    });
    candidates.extend(globbed);
    for candidate in candidates {
        if !candidate.is_file() {
            continue;
        }
        let Some(pairs) = lua_depot_pins(&candidate) else {
            continue;
        };
        if pairs.is_empty() {
            continue;
        }
        if ours.iter().all(|m| pairs.iter().any(|(_, t)| t == m)) {
            return Ok(String::new());
        }
        let candidate_str = candidate.to_string_lossy().to_string();
        let theirs = pairs
            .iter()
            .map(|(d, m)| format!("depot {d} manifest {m}"))
            .collect::<Vec<_>>()
            .join(", ");
        let quote = '"';
        let head = format!(
            "this fix's lua ({candidate_str}) pins {theirs}, and this folder holds {}",
            held.join(", ")
        );
        let tail = format!(
            ". The fix is built for the build its lua names, so applying it here is what crashed app 3768760. Download that build first -- `zaku luatools {quote}{candidate_str}{quote}` -- or pass --force to apply it anyway."
        );
        return Ok(format!("{head}{tail}"));
    }
    Ok(String::new())
}

struct AppliedFile {
    relative_path: String,
    action: String,
    hash_after: String,
}

fn sha256_file(path: &Path) -> Result<String, std::io::Error> {
    let mut file = std::fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("sha256:{:x}", digest.finalize()))
}

fn safe_key(fix_id: &str) -> String {
    let replaced: String = fix_id
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let normalized: String = replaced.nfc().collect();
    let cleaned = normalized.trim_matches(|c| c == '.' || c == '_');
    if !cleaned.is_empty() {
        return cleaned.to_string();
    }
    let mut digest = Sha256::new();
    digest.update(fix_id.as_bytes());
    format!("fix-{}", &format!("{:x}", digest.finalize())[..16])
}

fn iso_now() -> String {
    let ms = pinned::now_ms();
    let total_secs = (ms / 1000.0).floor() as i64;
    let millis = ((ms - total_secs as f64 * 1000.0).floor() as i64).rem_euclid(1000);
    let micros = millis * 1000;
    let days = total_secs.div_euclid(86400);
    let secs_of_day = total_secs.rem_euclid(86400);
    let (year, month, day) = civil_from_days(days);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    let frac = if micros != 0 {
        format!(".{micros:06}")
    } else {
        String::new()
    };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{frac}+00:00")
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn as_int(value: &Value) -> i64 {
    match value {
        Value::Number(n) => n.as_i64().unwrap_or(0),
        Value::Bool(b) => i64::from(*b),
        Value::String(s) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

fn folder_manifests(root: &str) -> Vec<i64> {
    let root_path = Path::new(root);
    if let Ok(text) = std::fs::read_to_string(root_path.join(".zaku").join("build.json"))
        && let Ok(Value::Object(record)) = serde_json::from_str::<Value>(&text)
        && let Some(Value::Array(depots)) = record.get("depots")
    {
        let mut out = Vec::new();
        for depot in depots {
            let depot_id = depot.get("depot").map(as_int).unwrap_or(0);
            let manifest_id = depot.get("manifest").map(as_int).unwrap_or(0);
            if depot_id != 0 && manifest_id != 0 {
                out.push(manifest_id);
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    let mut out = Vec::new();
    if let Ok(text) = std::fs::read_to_string(root_path.join("Zakuinfo.txt")) {
        for line in text.lines() {
            let trimmed = line.trim_start();
            let digits_end = trimmed
                .char_indices()
                .take_while(|(_, c)| c.is_ascii_digit())
                .last()
                .map(|(i, c)| i + c.len_utf8())
                .unwrap_or(0);
            if digits_end == 0 {
                continue;
            }
            let rest = trimmed[digits_end..].trim_start();
            if rest.len() == trimmed[digits_end..].len() {
                continue;
            }
            let manifest_end = rest
                .char_indices()
                .take_while(|(_, c)| c.is_ascii_digit())
                .last()
                .map(|(i, c)| i + c.len_utf8())
                .unwrap_or(0);
            if manifest_end < 6 {
                continue;
            }
            let after = &rest[manifest_end..];
            if !after.is_empty() && !after.starts_with(char::is_whitespace) {
                continue;
            }
            if let Ok(manifest_id) = rest[..manifest_end].parse::<i64>() {
                out.push(manifest_id);
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn write_record(
    root: &str,
    appid: i64,
    fix_id: &str,
    title: &str,
    applied_at: &str,
    source: &str,
    manifests: &[i64],
    files: &[AppliedFile],
) -> Result<String, String> {
    let dir = Path::new(root).join(".zaku-fixes");
    let path = dir.join(format!("{}.json", safe_key(fix_id)));
    std::fs::create_dir_all(&dir).map_err(|e| io_err_string(&e, &dir.display().to_string()))?;
    let mut set = manifests.to_vec();
    set.sort_unstable();
    set.dedup();
    let file_values: Vec<Value> = files
        .iter()
        .map(|f| {
            let mut m = Map::new();
            m.insert("relative_path".into(), json!(f.relative_path));
            m.insert("action".into(), json!(f.action));
            m.insert("hash_after".into(), json!(f.hash_after));
            Value::Object(m)
        })
        .collect();
    let mut record = Map::new();
    record.insert("version".into(), json!(2));
    record.insert("appid".into(), json!(appid));
    record.insert("fix_id".into(), json!(fix_id));
    record.insert("title".into(), json!(title));
    record.insert("applied_at".into(), json!(applied_at));
    record.insert("source".into(), json!(source));
    record.insert("manifests".into(), json!(set));
    record.insert("files".into(), Value::Array(file_values));
    let body = serde_json::to_string_pretty(&Value::Object(record)).map_err(|e| e.to_string())?;
    let path_string = path.display().to_string();
    std::fs::write(&path, python_text(&format!("{body}\n")))
        .map_err(|e| io_err_string(&e, &path_string))?;
    Ok(path_string)
}

/// Text mode on Windows turns every newline into CRLF, as `Path.write_text` does.
fn python_text(text: &str) -> String {
    if cfg!(windows) {
        text.replace('\n', "\r\n")
    } else {
        text.to_string()
    }
}

fn io_err_string(err: &std::io::Error, path: &str) -> String {
    match err.raw_os_error() {
        Some(13) => format!("[Errno 13] Permission denied: {}", py_repr(path)),
        Some(2) => format!("[Errno 2] No such file or directory: {}", py_repr(path)),
        Some(code) => {
            let text = err.to_string();
            let head = text.split(" (os error").next().unwrap_or("error");
            format!("[Errno {code}] {head}: {}", py_repr(path))
        }
        None => err.to_string(),
    }
}

fn py_json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if (c as u32) > 0x7e => {
                let code = c as u32;
                if code <= 0xffff {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    let v = code - 0x10000;
                    out.push_str(&format!(
                        "\\u{:04x}\\u{:04x}",
                        0xd800 + (v >> 10),
                        0xdc00 + (v & 0x3ff)
                    ));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn py_json_sorted(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => py_json_string(s),
        Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(py_json_sorted)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{}: {}", py_json_string(k), py_json_sorted(&map[k])))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn library_dir() -> String {
    if let Ok(over) = std::env::var("ZAKURO_LIBRARY_DIR") {
        let trimmed = over.trim();
        if !trimmed.is_empty() {
            return expanduser(trimmed);
        }
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_default();
    format!("{home}/.local/share/zaku")
}

fn append_library_fix(appid: i64, fix_id: &str, state: &str, detail: &str) -> Result<(), ()> {
    let path = Path::new(&library_dir()).join("library.jsonl");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    let mut latest: Option<Value> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if value.get("appid").map(as_int).unwrap_or(0) == appid {
            latest = Some(value);
        }
    }
    let Some(entry) = latest else {
        return Ok(());
    };
    let text_of = |key: &str| -> String {
        match entry.get(key) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => python_str(other),
        }
    };
    let depots: Vec<Value> = entry
        .get("depots")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(Value::is_object)
        .collect();
    let key_origins: Map<String, Value> = match entry.get("key_origins") {
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, v)| (k.clone(), json!(as_int(v))))
            .collect(),
        _ => Map::new(),
    };
    let mut fix = Map::new();
    fix.insert("fix_id".into(), json!(fix_id));
    fix.insert("state".into(), json!(state));
    fix.insert("detail".into(), json!(detail));
    fix.insert("applied_at".into(), json!(iso_now()));
    let status = entry
        .get("status")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut out = Map::new();
    out.insert("version".into(), json!(1));
    out.insert("appid".into(), json!(appid));
    out.insert("name".into(), json!(text_of("name")));
    out.insert("dest".into(), json!(text_of("dest")));
    out.insert("branch".into(), json!(text_of("branch")));
    out.insert("fetched_at".into(), json!(text_of("fetched_at")));
    out.insert("tool_version".into(), json!(text_of("tool_version")));
    out.insert(
        "size_on_disk".into(),
        json!(entry.get("size_on_disk").map(as_int).unwrap_or(0)),
    );
    out.insert(
        "transferred".into(),
        json!(entry.get("transferred").map(as_int).unwrap_or(0)),
    );
    out.insert("key_origins".into(), Value::Object(key_origins));
    out.insert("depots".into(), Value::Array(depots));
    out.insert(
        "buildid".into(),
        json!(entry.get("buildid").map(as_int).unwrap_or(0)),
    );
    out.insert("build_source".into(), json!(text_of("build_source")));
    out.insert("fix".into(), Value::Object(fix));
    out.insert("status".into(), Value::Object(status));
    let line = py_json_sorted(&Value::Object(out));
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|_| ())?;
    file.write_all(python_text(&format!("{line}\n")).as_bytes())
        .map_err(|_| ())?;
    Ok(())
}

fn note_history(root: &str, fix_id: &str, appid: i64, state: &str, detail: &str) {
    let mut resolved = appid;
    if resolved == 0
        && let Ok(text) = std::fs::read_to_string(Path::new(root).join("steam_appid.txt"))
    {
        resolved = text.trim().parse::<i64>().unwrap_or(0);
    }
    if resolved == 0 {
        return;
    }
    let _ = append_library_fix(resolved, fix_id, state, detail);
}

fn extract_options(options: &Value) -> Result<Map<String, Value>, String> {
    let attrs = attrs_of(options).ok_or_else(|| missing_attr(options, "fix_id"))?;
    Ok(attrs)
}

fn opt_string(attrs: &Map<String, Value>, name: &str, default: &str) -> String {
    attrs
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| default.to_string())
}

fn opt_int(attrs: &Map<String, Value>, name: &str) -> i64 {
    match attrs.get(name) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::Bool(true)) => 1,
        _ => 0,
    }
}

fn opt_bool(attrs: &Map<String, Value>, name: &str) -> bool {
    attrs.get(name).is_some_and(truthy)
}

fn apply_from_options(game_dir: &Value, options: &Value) -> Result<Value, String> {
    let root = path_arg(game_dir)?;
    let attrs = extract_options(options)?;
    let fix_id = opt_string(&attrs, "fix_id", "");
    let title = opt_string(&attrs, "title", "");
    let appid = opt_int(&attrs, "appid");
    let archive_raw = attrs
        .get("archive")
        .cloned()
        .unwrap_or(Value::String(String::new()));
    let dry_run = opt_bool(&attrs, "dry_run");
    let force = opt_bool(&attrs, "force");
    let for_lua = attrs
        .get("for_lua")
        .cloned()
        .unwrap_or(Value::String(String::new()));
    if !truthy(&archive_raw) {
        return Ok(outcome_marker(
            &root,
            FAILED_STATE,
            false,
            &fix_id,
            &title,
            appid,
            "",
            &[],
            0,
            0,
            0,
            "",
            "no archive given; --from is required",
            &[],
        ));
    }
    let archive = expanded_path_arg(&archive_raw)?;
    let archive_key = Value::String(archive.clone());
    match plan_members(&root, &archive, &archive_key) {
        Err(err) => {
            let reason = err
                .strip_prefix("fixapply.Refused: ")
                .unwrap_or(&err)
                .to_string();
            Ok(outcome_marker(
                &root,
                FAILED_STATE,
                false,
                &fix_id,
                &title,
                appid,
                "",
                &[],
                0,
                0,
                0,
                "nothing was written",
                &reason,
                &[],
            ))
        }
        Ok(members) => {
            let added = members.iter().filter(|m| m.action == "added").count() as i64;
            let modified = members.iter().filter(|m| m.action == "modified").count() as i64;
            if !force {
                let api: Vec<String> = members
                    .iter()
                    .filter_map(|m| {
                        let name = m.relative_path.rsplit('/').next().unwrap_or_default();
                        if STEAM_API_NAMES.contains(&name.to_lowercase().as_str()) {
                            Some(m.relative_path.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                let mut deployed: Vec<String> = Vec::new();
                for member in &api {
                    let folder = Path::new(&root)
                        .join(member.replace('/', "\\"))
                        .parent()
                        .map(|p| p.to_path_buf());
                    if let Some(folder) = folder {
                        for name in ["steamclient64.dll", "steamclient.dll", "coldloader.dll"] {
                            if folder.join(name).is_file() && !deployed.iter().any(|d| d == name) {
                                deployed.push(name.to_string());
                            }
                        }
                    }
                }
                if !api.is_empty() && !deployed.is_empty() {
                    let reason = format!(
                        "this fix supplies its own Steam API ({}), and `zaku fix` has already deployed another one here ({}). The fix would replace steam_api64.dll but the emulated client and the coldloader would both survive -- two Steam API implementations in one process, which is how app 3768760 crashed on launch with nothing in any log. Run `zaku fix --restore {root}` first, then apply this fix on its own; it needs no emulator, because it is one.",
                        api.join(", "),
                        deployed.join(", ")
                    );
                    return Ok(outcome_marker(
                        &root,
                        FAILED_STATE,
                        false,
                        &fix_id,
                        &title,
                        appid,
                        "",
                        &[],
                        added,
                        modified,
                        0,
                        "nothing was written",
                        &reason,
                        &[],
                    ));
                }
            }
            if !force {
                let wrong = build_mismatch(
                    Value::String(archive.clone()),
                    Value::String(root.clone()),
                    for_lua.clone(),
                )?;
                if !wrong.is_empty() {
                    return Ok(outcome_marker(
                        &root,
                        FAILED_STATE,
                        false,
                        &fix_id,
                        &title,
                        appid,
                        "",
                        &[],
                        0,
                        0,
                        0,
                        "nothing was written",
                        &wrong,
                        &[],
                    ));
                }
            }
            let written: Vec<String> = members.iter().map(|m| m.relative_path.clone()).collect();
            if dry_run {
                return Ok(outcome_marker(
                    &root,
                    DRY_RUN,
                    true,
                    &fix_id,
                    &title,
                    appid,
                    "",
                    &written,
                    added,
                    modified,
                    0,
                    &format!(
                        "would write {} file(s): {added} added, {modified} replaced",
                        members.len()
                    ),
                    "",
                    &[],
                ));
            }
            let bytes = match std::fs::read(&archive) {
                Ok(bytes) => bytes,
                Err(exc) => {
                    return Ok(outcome_marker(
                        &root,
                        FAILED_STATE,
                        false,
                        &fix_id,
                        &title,
                        appid,
                        "",
                        &[],
                        added,
                        modified,
                        0,
                        "nothing was written",
                        &format!("could not read the archive: {exc}"),
                        &[],
                    ));
                }
            };
            let entries = zip_entries(&bytes).unwrap_or_default();
            let root_name = Path::new(&root)
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
                .unwrap_or_else(|| root.clone());
            let manifests = folder_manifests(&root);
            let applied_at = iso_now();
            let mut record_files: Vec<AppliedFile> = members
                .iter()
                .map(|m| AppliedFile {
                    relative_path: m.relative_path.clone(),
                    action: m.action.clone(),
                    hash_after: String::new(),
                })
                .collect();
            let record_path = match write_record(
                &root,
                appid,
                &fix_id,
                &title,
                &applied_at,
                &archive,
                &manifests,
                &record_files,
            ) {
                Ok(path) => path,
                Err(exc) => {
                    return Ok(outcome_marker(
                        &root,
                        FAILED_STATE,
                        false,
                        &fix_id,
                        &title,
                        appid,
                        "",
                        &[],
                        added,
                        modified,
                        0,
                        "nothing was written",
                        &format!("could not write the fix record, so nothing was applied: {exc}"),
                        &[],
                    ));
                }
            };
            let mut landed: Vec<AppliedFile> = Vec::new();
            let mut written_names: Vec<String> = Vec::new();
            let mut failed = 0i64;
            for (member, placeholder) in members.iter().zip(record_files.iter_mut()) {
                let attempt = (|| -> Result<String, String> {
                    let entry = entries
                        .get(member.zip_index)
                        .ok_or_else(|| "File is not a zip file".to_string())?;
                    let data = extract_zip_entry(&bytes, entry)?;
                    let target = Path::new(&member.target);
                    if let Some(parent) = target.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| io_err_string(&e, &parent.display().to_string()))?;
                    }
                    std::fs::write(target, &data).map_err(|e| io_err_string(&e, &member.target))?;
                    sha256_file(target).map_err(|e| io_err_string(&e, &member.target))
                })();
                match attempt {
                    Ok(hash) => {
                        placeholder.hash_after = hash.clone();
                        landed.push(AppliedFile {
                            relative_path: member.relative_path.clone(),
                            action: member.action.clone(),
                            hash_after: hash,
                        });
                        written_names.push(member.relative_path.clone());
                    }
                    Err(_) => {
                        failed += 1;
                    }
                }
            }
            record_files = landed;
            let _ = write_record(
                &root,
                appid,
                &fix_id,
                &title,
                &applied_at,
                &archive,
                &manifests,
                &record_files,
            );
            let (state, ok, detail, reason) = if failed > 0 {
                (
                    FAILED_STATE,
                    false,
                    format!(
                        "{} of {} file(s) written",
                        written_names.len(),
                        members.len()
                    ),
                    format!(
                        "{failed} file(s) could not be written and are named in the log above; the record lists only the {} that are there",
                        written_names.len()
                    ),
                )
            } else {
                (
                    APPLIED,
                    true,
                    format!(
                        "wrote {} file(s) into {root_name}: {added} added, {modified} replaced",
                        written_names.len()
                    ),
                    String::new(),
                )
            };
            note_history(&root, &fix_id, appid, state, &detail);
            Ok(outcome_marker(
                &root,
                state,
                ok,
                &fix_id,
                &title,
                appid,
                &record_path,
                &written_names,
                added,
                modified,
                0,
                &detail,
                &reason,
                &[],
            ))
        }
    }
}

/// Port of `apply` (`fixapply.py:396`).
pub fn apply(game_dir: Value, options: Value) -> Result<Value, String> {
    apply_from_options(&game_dir, &options)
}

/// Port of `apply_zip` (`fixapply.py:520`).
pub fn apply_zip(
    game_dir: Value,
    archive: Value,
    fix_id: String,
    title: String,
    appid: i64,
    dry_run: bool,
    for_lua: String,
) -> Result<Value, String> {
    let mut attrs = Map::new();
    attrs.insert("archive".into(), json!(str_value(&archive)));
    attrs.insert("fix_id".into(), json!(fix_id));
    attrs.insert("title".into(), json!(title));
    attrs.insert("appid".into(), json!(appid));
    attrs.insert("dry_run".into(), json!(dry_run));
    attrs.insert("for_lua".into(), json!(for_lua));
    let options = json!({"$object": "Options", "attrs": Value::Object(attrs)});
    apply_from_options(&game_dir, &options)
}

const USER_AGENT: &str = "zaku/1 (+https://localhost)";
const API_BASE: &str = "https://lua.tools";
const ENV_TOKEN: &str = "ZY_FIXES_TOKEN";

enum FetchError {
    Unreachable(String),
    Raised(String),
}

fn is_fix(fix: &Value) -> bool {
    fix.get("$object").and_then(Value::as_str) == Some("Fix")
        && fix.get("attrs").is_some_and(Value::is_object)
}

fn fix_attr(fix: &Value, attr: &str) -> Result<Value, String> {
    if let Some(attrs) = attrs_of(fix)
        && let Some(v) = attrs.get(attr)
    {
        return Ok(v.clone());
    }
    Err(missing_attr(fix, attr))
}

fn fix_filename(fix: &Value, slot: &str) -> Result<String, String> {
    if !is_fix(fix) {
        return Err(missing_attr(fix, "filename"));
    }
    let key = if slot == "manifest" {
        "manifest_filename"
    } else {
        "fix_filename"
    };
    let given = fix_attr(fix, key)?;
    if truthy(&given) {
        return Ok(python_str(&given));
    }
    let app_v = fix_attr(fix, "appid")?;
    let app = if truthy(&app_v) {
        python_str(&app_v)
    } else {
        "unknown".into()
    };
    Ok(if slot == "manifest" {
        format!("{app}.zip")
    } else {
        format!("{app}_fix.zip")
    })
}

fn fix_has_slot(fix: &Value, slot: &str) -> Result<bool, String> {
    if !is_fix(fix) {
        return Err(missing_attr(fix, "has_slot"));
    }
    let key = if slot == "manifest" {
        "has_manifest"
    } else {
        "has_fix"
    };
    Ok(truthy(&fix_attr(fix, key)?))
}

fn path_parent(path: &str) -> String {
    match Path::new(path).parent() {
        Some(par) => par.to_string_lossy().to_string(),
        None => path.to_string(),
    }
}

fn path_join(base: &str, name: &str) -> String {
    py_windows_path(&Path::new(base).join(name).to_string_lossy())
}

fn game_text(game_dir: &Value) -> String {
    match game_dir {
        Value::String(s) => s.clone(),
        Value::Object(o) if o.len() == 1 && o.contains_key("$path") => {
            path_arg(game_dir).unwrap_or_default()
        }
        other => python_str(other),
    }
}

fn env_token() -> String {
    std::env::var(ENV_TOKEN)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn http_request(url: &str, bearer: Option<&str>) -> Result<(u16, Vec<u8>), String> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(60)))
        .http_status_as_error(false)
        .tls_config(tls)
        .build();
    let agent: ureq::Agent = config.into();
    let mut builder = ureq::http::Request::builder()
        .method("GET")
        .uri(url)
        .header("User-Agent", USER_AGENT);
    if let Some(token) = bearer {
        builder = builder.header("Authorization", format!("Bearer {token}"));
    }
    let request = builder.body(()).map_err(|e| e.to_string())?;
    let mut response = agent.run(request).map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    Ok((status, body))
}

fn download_slot(fix_id: &Value, slot: &str, dest: &str, token: &str) -> Result<(), FetchError> {
    let raw = if token.is_empty() {
        env_token()
    } else {
        token.to_string()
    };
    let bearer = raw.trim().to_string();
    if bearer.is_empty() {
        return Err(FetchError::Unreachable(format!(
            "downloading a fix's {slot} needs a lua.tools access token, and this run is a guest -- none is configured. Run `/login` in the LuaTools Discord bot, then `zaku auth luatools --code <CODE>`; the session that stores renews itself. Setting ZY_FIXES_TOKEN directly also works. Browsing needs no token: `zaku fixes` works as a guest. Downloads are capped at 25 per day server-side."
        )));
    }
    let fix = match fix_id {
        Value::String(s) => s.trim().to_string(),
        other => return Err(FetchError::Raised(missing_attr(other, "strip"))),
    };
    if fix.is_empty() {
        return Err(FetchError::Unreachable("no fix id given".into()));
    }
    let url = format!("{API_BASE}/api/denuvo/download?fix={fix}&slot={slot}");
    let (status, body) = http_request(&url, Some(&bearer))
        .map_err(|exc| FetchError::Unreachable(format!("{url} -> {exc}")))?;
    if status == 401 {
        return Err(FetchError::Unreachable("lua.tools rejected the token (HTTP 401); it has expired or been revoked. Refresh it and try again.".into()));
    }
    if status != 200 {
        return Err(FetchError::Unreachable(format!(
            "the fix download answered HTTP {status}"
        )));
    }
    let text = String::from_utf8_lossy(&body);
    let parsed: Value = serde_json::from_str(&text).map_err(|exc| {
        FetchError::Unreachable(format!(
            "the fix download did not answer with a URL ({exc})"
        ))
    })?;
    let url = match &parsed {
        Value::Object(map) => map
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        other => {
            let exc = format!("'{}' object has no attribute 'get'", type_name(other));
            return Err(FetchError::Unreachable(format!(
                "the fix download did not answer with a URL ({exc})"
            )));
        }
    };
    if url.is_empty() {
        return Err(FetchError::Unreachable(
            "the fix download answered with an empty URL".into(),
        ));
    }
    let out = Path::new(dest);
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| FetchError::Raised(io_err_string(&e, &parent.to_string_lossy())))?;
    }
    let (_, bytes) = http_request(&url, None)
        .map_err(|exc| FetchError::Unreachable(format!("{url} -> {exc}")))?;
    std::fs::write(out, bytes)
        .map_err(|e| FetchError::Unreachable(format!("{url} -> {}", io_err_string(&e, dest))))?;
    Ok(())
}

/// Port of `manifest_slot_name` (`fixapply.py:534`).
pub fn manifest_slot_name(fix: Value) -> Result<String, String> {
    let name = fix_filename(&fix, "manifest")?;
    if name.to_lowercase().ends_with(".lua") {
        return Ok(name);
    }
    let app_v = fix_attr(&fix, "appid")?;
    let app = if truthy(&app_v) {
        python_str(&app_v)
    } else {
        "unknown".into()
    };
    if name.to_lowercase().ends_with(".zip") && name.len() >= 4 {
        return Ok(format!("{}.lua", &name[..name.len() - 4]));
    }
    Ok(format!("{app}.lua"))
}

/// Port of `from_download` (`fixapply.py:552`).
#[allow(clippy::too_many_arguments)]
pub fn from_download(
    game_dir: Value,
    fix: Value,
    appid: i64,
    dest: Value,
    token: String,
    lua_dest: Value,
    for_lua: String,
) -> Result<Value, String> {
    let target = if truthy(&dest) {
        expanded_path_arg(&dest)?
    } else {
        let game = path_arg(&game_dir)?;
        path_join(&path_parent(&game), &fix_filename(&fix, "fix")?)
    };
    let mut lua_path = String::new();
    if !for_lua.is_empty() {
        lua_path = for_lua;
    } else if fix_has_slot(&fix, "manifest")? {
        let where_dir = if truthy(&lua_dest) {
            expanded_path_arg(&lua_dest)?
        } else {
            path_parent(&target)
        };
        let lua_file = path_join(&where_dir, &manifest_slot_name(fix.clone())?);
        let fix_id_val = fix_attr(&fix, "id")?;
        match download_slot(&fix_id_val, "manifest", &lua_file, &token) {
            Ok(()) => lua_path = lua_file,
            Err(FetchError::Unreachable(msg)) => {
                let fix_id = python_str(&fix_id_val);
                let title = python_str(&fix_attr(&fix, "title")?);
                let manifest_name = python_str(&fix_attr(&fix, "manifest_filename")?);
                let reason = format!(
                    "this fix pins a build ({manifest_name}), and the lua saying which one could not be fetched ({msg}); applying it without checking the build it was made for is the crash the check exists to prevent, so it is not applied"
                );
                return Ok(outcome_marker(
                    &game_text(&game_dir),
                    FAILED_STATE,
                    false,
                    &fix_id,
                    &title,
                    appid,
                    "",
                    &[],
                    0,
                    0,
                    0,
                    "",
                    &reason,
                    &[],
                ));
            }
            Err(FetchError::Raised(msg)) => return Err(msg),
        }
    }
    let fix_id_val = fix_attr(&fix, "id")?;
    if let Err(err) = download_slot(&fix_id_val, "fix", &target, &token) {
        return match err {
            FetchError::Unreachable(msg) => {
                let fix_id = python_str(&fix_id_val);
                let title = python_str(&fix_attr(&fix, "title")?);
                Ok(outcome_marker(
                    &game_text(&game_dir),
                    FAILED_STATE,
                    false,
                    &fix_id,
                    &title,
                    appid,
                    "",
                    &[],
                    0,
                    0,
                    0,
                    "",
                    &msg,
                    &[],
                ))
            }
            FetchError::Raised(msg) => Err(msg),
        };
    }
    let fix_id = python_str(&fix_id_val);
    let title = python_str(&fix_attr(&fix, "title")?);
    apply_zip(
        game_dir,
        Value::String(target),
        fix_id,
        title,
        appid,
        false,
        lua_path,
    )
}

fn path_name(game: &str) -> String {
    let normalized = py_windows_path(game);
    let trimmed = normalized.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() || trimmed == "." {
        return String::new();
    }
    let last = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
    if last == ".." {
        return "..".into();
    }
    last.to_string()
}

/// Port of `summarise` (`fixapply.py:673`).
pub fn summarise(outcomes: Vec<Value>) -> Result<String, String> {
    let mut done = 0i64;
    let mut failed: Vec<Value> = Vec::new();
    let mut dry = 0i64;
    for outcome in &outcomes {
        let attrs = attrs_of(outcome).ok_or_else(|| missing_attr(outcome, "state"))?;
        let state = attrs.get("state").and_then(Value::as_str).unwrap_or("");
        if state == APPLIED {
            done += 1;
        } else if state == FAILED_STATE {
            failed.push(outcome.clone());
        } else if state == DRY_RUN {
            dry += 1;
        }
    }
    let mut lines = vec![format!(
        "{done} applied, {} failed, {dry} dry of {}",
        failed.len(),
        outcomes.len()
    )];
    for outcome in &failed {
        let attrs = attrs_of(outcome).unwrap_or_default();
        let game = attrs.get("game").and_then(Value::as_str).unwrap_or("");
        let humanise = |v: Option<&Value>| -> String {
            match v {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => String::new(),
                Some(other) => python_str(other),
            }
        };
        let reason = humanise(attrs.get("reason"));
        let detail = humanise(attrs.get("detail"));
        let text = if !reason.is_empty() { reason } else { detail };
        lines.push(format!("  {}: {text}", path_name(game)));
    }
    Ok(lines.join("\n"))
}

#[cfg(feature = "python-module")]
mod conv {
    use super::*;
    use pyo3::prelude::*;
    use pyo3::types::{PyDict, PyFloat, PyList, PyTuple};

    fn instance(py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
        let modules = py.import("sys")?.getattr("modules")?;
        if let Ok(module) = modules.get_item("fixapply")
            && let Ok(cls) = module.getattr(name)
            && let Ok(obj) = cls.call_method1("__new__", (&cls,))
            && obj.hasattr("__dict__").unwrap_or(false)
        {
            return Ok(obj.unbind());
        }
        let builtins = py.import("builtins")?;
        let attrs = PyDict::new(py);
        let cls = builtins
            .getattr("type")?
            .call1((name, PyTuple::empty(py), attrs))?;
        cls.call0().map(|o| o.unbind())
    }

    /// Records an output value back to Python objects (object markers become
    /// attribute shells named after the source class).
    pub fn out_to_py(py: Python<'_>, v: &Value) -> PyResult<Py<PyAny>> {
        match v {
            Value::Array(items) => {
                let list = PyList::empty(py);
                for item in items {
                    list.append(out_to_py(py, item)?)?;
                }
                Ok(list.into_any().unbind())
            }
            Value::Object(o)
                if o.get("$object").is_some_and(Value::is_string)
                    && o.get("attrs").is_some_and(Value::is_object) =>
            {
                let name = o["$object"].as_str().unwrap_or_default();
                let attrs = o["attrs"].as_object().cloned().unwrap_or_default();
                let attrs_dict = PyDict::new(py);
                for (k, x) in &attrs {
                    attrs_dict.set_item(k, out_to_py(py, x)?)?;
                }
                let dummy = instance(py, name)?;
                let d = dummy.bind(py).getattr("__dict__")?;
                d.cast::<PyDict>()?.update(attrs_dict.as_mapping())?;
                Ok(dummy)
            }
            Value::Object(o) if o.len() == 1 && o.contains_key("$float") => {
                let text = o["$float"].as_str().unwrap_or("0.0");
                let x: f64 = text.parse().unwrap_or(f64::NAN);
                Ok(PyFloat::new(py, x).into_any().unbind())
            }
            Value::Object(o) if o.len() == 1 && o.contains_key("$path") => {
                let path = py.import("pathlib")?.getattr("Path")?;
                Ok(path
                    .call1((o["$path"].as_str().unwrap_or_default(),))?
                    .unbind())
            }
            Value::Object(o) if o.len() == 1 && o.get("$repr").is_some_and(Value::is_string) => {
                let builtins = py.import("builtins")?;
                let attrs = PyDict::new(py);
                let cls = builtins
                    .getattr("type")?
                    .call1(("repr", PyTuple::empty(py), attrs))?;
                cls.call0().map(|o| o.unbind())
            }
            Value::Object(o)
                if o.len() == 2
                    && o.get("$repr").is_some_and(Value::is_string)
                    && o.get("text").is_some_and(Value::is_string) =>
            {
                let locals = PyDict::new(py);
                locals.set_item("name", o["$repr"].as_str().unwrap_or("object"))?;
                locals.set_item("text", o["text"].as_str().unwrap_or_default())?;
                let cls = py.eval(
                    c"type(name, (), {'__slots__': (), '__repr__': (lambda self, t=text: t)})",
                    None,
                    Some(&locals),
                )?;
                cls.call0().map(|o| o.unbind())
            }
            _ => crate::pyconv::to_py(py, v),
        }
    }
}

#[cfg(feature = "python-module")]
pub use conv::out_to_py;
