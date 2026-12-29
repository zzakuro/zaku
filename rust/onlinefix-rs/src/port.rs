//! The Rust port of `onlinefix.py`: page decoding, anchor parsing, title scoring and URL helpers.
//!
//! Network, filesystem, subprocess and callable-based exports stay in Python. Python's standard
//! library codecs and URL/HTML helpers are supplied by the generated module through callbacks so
//! their exact behavior is preserved.

#![forbid(unsafe_code)]

use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command; // SPAWNS: onlinefix.py:361 probes and runs the external 7z/unrar extractors
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Starts a child with no console window on Windows, so a GUI run does not
/// open a command prompt for every helper it starts.
fn no_window(command: Command) -> Command {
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

const BASE: &str = "https://online-fix.me";
pub const ARCHIVE_PASSWORD: &str = "online-fix.me";
const MARKER: &str = ".onlinefix_applied";
const MATCH_THRESHOLD: f64 = 0.5;
const DOWNLOAD_TEXT: &str = "Скачать фикс с сервера";
const ARCHIVE_SUFFIXES: (&str, &str, &str) = (".rar", ".zip", ".7z");

type DecodeFn = fn(&[u8], &str, bool) -> Result<Option<String>, String>;
type MapFn = fn(&str) -> String;
type JoinFn = fn(&str, &str) -> String;

static DECODE_HELPER: OnceLock<DecodeFn> = OnceLock::new();
static UNESCAPE_HELPER: OnceLock<MapFn> = OnceLock::new();
static URLJOIN_HELPER: OnceLock<JoinFn> = OnceLock::new();
static URLPATH_HELPER: OnceLock<MapFn> = OnceLock::new();

/// Install the Python standard-library helpers used by `decode`, `anchors` and URL parsing.
pub fn set_python_helpers(
    decode: DecodeFn,
    unescape: MapFn,
    urljoin: JoinFn,
    url_path_lower: MapFn,
) {
    let _ = DECODE_HELPER.set(decode);
    let _ = UNESCAPE_HELPER.set(unescape);
    let _ = URLJOIN_HELPER.set(urljoin);
    let _ = URLPATH_HELPER.set(url_path_lower);
}

const CP1251_HIGH: [u16; 128] = [
    0x0402, 0x0403, 0x201A, 0x0453, 0x201E, 0x2026, 0x2020, 0x2021, 0x20AC, 0x2030, 0x0409, 0x2039,
    0x040A, 0x040C, 0x040B, 0x040F, 0x0452, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x0098, 0x2122, 0x0459, 0x203A, 0x045A, 0x045C, 0x045B, 0x045F, 0x00A0, 0x040E, 0x045E, 0x0408,
    0x00A4, 0x0490, 0x00A6, 0x00A7, 0x0401, 0x00A9, 0x0404, 0x00AB, 0x00AC, 0x00AD, 0x00AE, 0x0407,
    0x00B0, 0x00B1, 0x0406, 0x0456, 0x0491, 0x00B5, 0x00B6, 0x00B7, 0x0451, 0x2116, 0x0454, 0x00BB,
    0x0458, 0x0405, 0x0455, 0x0457, 0x0410, 0x0411, 0x0412, 0x0413, 0x0414, 0x0415, 0x0416, 0x0417,
    0x0418, 0x0419, 0x041A, 0x041B, 0x041C, 0x041D, 0x041E, 0x041F, 0x0420, 0x0421, 0x0422, 0x0423,
    0x0424, 0x0425, 0x0426, 0x0427, 0x0428, 0x0429, 0x042A, 0x042B, 0x042C, 0x042D, 0x042E, 0x042F,
    0x0430, 0x0431, 0x0432, 0x0433, 0x0434, 0x0435, 0x0436, 0x0437, 0x0438, 0x0439, 0x043A, 0x043B,
    0x043C, 0x043D, 0x043E, 0x043F, 0x0440, 0x0441, 0x0442, 0x0443, 0x0444, 0x0445, 0x0446, 0x0447,
    0x0448, 0x0449, 0x044A, 0x044B, 0x044C, 0x044D, 0x044E, 0x044F,
];

fn cp1251_decode(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len());
    for &byte in raw {
        if byte < 0x80 {
            out.push(byte as char);
        } else {
            let code = CP1251_HIGH[(byte - 0x80) as usize];
            out.push(char::from_u32(u32::from(code)).unwrap_or('\u{fffd}'));
        }
    }
    out
}

fn cp1251_encode_char(ch: char) -> Option<u8> {
    let code = ch as u32;
    if code < 0x80 {
        return Some(code as u8);
    }
    if (0x0410..=0x042F).contains(&code) {
        return Some((code - 0x0410 + 0xC0) as u8);
    }
    if (0x0430..=0x044F).contains(&code) {
        return Some((code - 0x0430 + 0xE0) as u8);
    }
    for (index, &mapped) in CP1251_HIGH.iter().enumerate() {
        if u32::from(mapped) == code {
            return Some(index as u8 + 0x80);
        }
    }
    None
}

fn encode_form_cp1251(pairs: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    let mut out = String::new();
    for (index, (key, value)) in pairs.iter().enumerate() {
        if index > 0 {
            out.push('&');
        }
        for (part_index, part) in [key, value].iter().enumerate() {
            if part_index > 0 {
                out.push('=');
            }
            for ch in part.chars() {
                let Some(byte) = cp1251_encode_char(ch) else {
                    return Err(format!(
                        "UnicodeEncodeError: 'charmap' codec can't encode character {ch:?}"
                    ));
                };
                let ascii = byte as char;
                if ascii.is_ascii_alphanumeric() || matches!(ascii, '_' | '.' | '-' | '~') {
                    out.push(ascii);
                } else if ascii == ' ' {
                    out.push('+');
                } else {
                    out.push_str(&format!("%{byte:02X}"));
                }
            }
        }
    }
    Ok(out.into_bytes())
}

fn is_cp1251(encoding: &str) -> bool {
    matches!(
        encoding.to_ascii_lowercase().as_str(),
        "cp1251" | "windows-1251" | "windows_1251" | "windows1251"
    )
}

fn decode_once(raw: &[u8], encoding: &str, replace: bool) -> Result<Option<String>, String> {
    if let Some(helper) = DECODE_HELPER.get() {
        return helper(raw, encoding, replace);
    }
    if encoding.eq_ignore_ascii_case("utf-8") || encoding.eq_ignore_ascii_case("utf8") {
        return match String::from_utf8(raw.to_vec()) {
            Ok(text) => Ok(Some(text)),
            Err(_) if replace => Ok(Some(String::from_utf8_lossy(raw).into_owned())),
            Err(_) => Ok(None),
        };
    }
    if is_cp1251(encoding) {
        return Ok(Some(cp1251_decode(raw)));
    }
    Ok(None)
}

fn html_unescape_fallback(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let Some(end) = tail.find(';').filter(|end| *end <= 12) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let replacement = if let Some(digits) = entity
            .strip_prefix("#x")
            .or_else(|| entity.strip_prefix("#X"))
        {
            u32::from_str_radix(digits, 16)
                .ok()
                .and_then(char::from_u32)
        } else if let Some(digits) = entity.strip_prefix('#') {
            digits.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                "laquo" => Some('\u{ab}'),
                "raquo" => Some('\u{bb}'),
                _ => None,
            }
        };
        if let Some(ch) = replacement {
            out.push(ch);
            rest = &tail[end + 1..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn html_unescape(text: &str) -> String {
    match UNESCAPE_HELPER.get() {
        Some(helper) => helper(text),
        None => html_unescape_fallback(text),
    }
}

fn normalize_url_path(url: &str) -> String {
    let (prefix, path) = match url.split_once("://") {
        Some((scheme, rest)) => {
            let host_end = rest.find('/').unwrap_or(rest.len());
            let split = scheme.len() + 3 + host_end;
            (&url[..split], &url[split..])
        }
        None => ("", url),
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("{prefix}{}", parts.join("/"))
}

fn url_join(base: &str, href: &str) -> String {
    if let Some(helper) = URLJOIN_HELPER.get() {
        return helper(base, href);
    }
    if href.contains("://") || base.is_empty() {
        return href.to_string();
    }
    if href.starts_with("//") {
        let scheme = base.split_once("://").map_or("https", |(before, _)| before);
        return format!("{scheme}:{href}");
    }
    let base_no_frag = base.split('#').next().unwrap_or(base);
    if let Some(fragment) = href.strip_prefix('#') {
        return format!("{base_no_frag}#{fragment}");
    }
    if href.starts_with('/') {
        let origin = base_no_frag
            .split_once("://")
            .map(|(scheme, rest)| {
                let host = rest.split('/').next().unwrap_or(rest);
                format!("{scheme}://{host}")
            })
            .unwrap_or_default();
        return normalize_url_path(&format!("{origin}{href}"));
    }
    let base_no_query = base_no_frag.split('?').next().unwrap_or(base_no_frag);
    if let Some(query) = href.strip_prefix('?') {
        return normalize_url_path(&format!("{base_no_query}?{query}"));
    }
    let scheme_end = base_no_query
        .find("://")
        .map(|index| index + 3)
        .unwrap_or(0);
    let dir = match base_no_query.rfind('/') {
        Some(index) if index >= scheme_end => &base_no_query[..=index],
        _ => {
            if base_no_query.contains("://") {
                return normalize_url_path(&format!("{base_no_query}/{href}"));
            }
            return href.to_string();
        }
    };
    normalize_url_path(&format!("{dir}{href}"))
}

fn url_path_lower(url: &str) -> String {
    if let Some(helper) = URLPATH_HELPER.get() {
        return helper(url);
    }
    let without_fragment = url.split('#').next().unwrap_or(url);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let path = match without_query.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("", |index| &rest[index..]),
        None => without_query,
    };
    path.to_lowercase()
}

#[cfg(unix)]
fn native_path(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().replace('\\', "/"))
}

#[cfg(not(unix))]
fn native_path(path: &Path) -> PathBuf {
    path.to_path_buf()
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                "int"
            } else {
                "float"
            }
        }
    }
}

fn tuple_value(items: Vec<Value>) -> Value {
    let mut map = Map::new();
    map.insert("$tuple".to_string(), Value::Array(items));
    Value::Object(map)
}

fn object_value(class: &str, attrs: Value) -> Value {
    let mut map = Map::new();
    map.insert("$object".to_string(), Value::String(class.to_string()));
    map.insert("attrs".to_string(), attrs);
    Value::Object(map)
}

/// Port of `decode` (`onlinefix.py:143`).
pub fn decode(raw: Vec<u8>, charset: String) -> Result<String, String> {
    for encoding in [charset.as_str(), "utf-8", "cp1251"] {
        if encoding.is_empty() {
            continue;
        }
        match decode_once(&raw, encoding, false)? {
            Some(text) => return Ok(text),
            None => continue,
        }
    }
    match decode_once(&raw, "cp1251", true)? {
        Some(text) => Ok(text),
        None => Ok(String::new()),
    }
}

fn anchor_pairs(html: &str) -> Result<Vec<(String, String)>, String> {
    let pattern = Regex::new(r#"(?is)<a\b[^>]*href="([^"]+)"[^>]*>(.*?)</a>"#)
        .map_err(|error| format!("RuntimeError: {error}"))?;
    let tags = Regex::new(r"<[^>]+>").map_err(|error| format!("RuntimeError: {error}"))?;
    let mut out = Vec::new();
    for captures in pattern.captures_iter(html) {
        let (Some(href), Some(inner)) = (captures.get(1), captures.get(2)) else {
            continue;
        };
        let stripped = tags.replace_all(inner.as_str(), " ");
        let unescaped = html_unescape(&stripped);
        let text = unescaped.split_whitespace().collect::<Vec<_>>().join(" ");
        out.push((href.as_str().to_string(), text));
    }
    Ok(out)
}

/// Port of `anchors` (`onlinefix.py:186`).
pub fn anchors(html: String) -> Result<Vec<serde_json::Value>, String> {
    let pairs = anchor_pairs(&html)?;
    Ok(pairs
        .into_iter()
        .map(|(href, text)| tuple_value(vec![Value::String(href), Value::String(text)]))
        .collect())
}

fn normalize_title(text: &str) -> String {
    text.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

struct SequenceMatcher {
    a: Vec<char>,
    b: Vec<char>,
    b2j: HashMap<char, Vec<usize>>,
}

impl SequenceMatcher {
    fn new(a: &str, b: &str) -> Self {
        let a_chars: Vec<char> = a.chars().collect();
        let b_chars: Vec<char> = b.chars().collect();
        let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
        for (index, ch) in b_chars.iter().enumerate() {
            b2j.entry(*ch).or_default().push(index);
        }
        if b_chars.len() >= 200 {
            let ntest = b_chars.len() / 100 + 1;
            b2j.retain(|_, indices| indices.len() <= ntest);
        }
        Self {
            a: a_chars,
            b: b_chars,
            b2j,
        }
    }

    fn find_longest_match(
        &self,
        alo: usize,
        ahi: usize,
        blo: usize,
        bhi: usize,
    ) -> (usize, usize, usize) {
        let mut besti = alo;
        let mut bestj = blo;
        let mut bestsize = 0usize;
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for i in alo..ahi {
            let mut newj2len: HashMap<usize, usize> = HashMap::new();
            if let Some(indices) = self.b2j.get(&self.a[i]) {
                for &j in indices {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let previous = if j == 0 {
                        0
                    } else {
                        j2len.get(&(j - 1)).copied().unwrap_or(0)
                    };
                    let k = previous + 1;
                    newj2len.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = newj2len;
        }
        while besti > alo && bestj > blo && self.a[besti - 1] == self.b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi
            && bestj + bestsize < bhi
            && self.a[besti + bestsize] == self.b[bestj + bestsize]
        {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    }

    fn matching_blocks(&self) -> Vec<(usize, usize, usize)> {
        let la = self.a.len();
        let lb = self.b.len();
        let mut queue: Vec<(usize, usize, usize, usize)> = vec![(0, la, 0, lb)];
        let mut blocks: Vec<(usize, usize, usize)> = Vec::new();
        while let Some((alo, ahi, blo, bhi)) = queue.pop() {
            let (i, j, k) = self.find_longest_match(alo, ahi, blo, bhi);
            if k > 0 {
                blocks.push((i, j, k));
                if alo < i && blo < j {
                    queue.push((alo, i, blo, j));
                }
                if i + k < ahi && j + k < bhi {
                    queue.push((i + k, ahi, j + k, bhi));
                }
            }
        }
        blocks.sort_unstable();
        let mut collapsed: Vec<(usize, usize, usize)> = Vec::new();
        let mut i1 = 0usize;
        let mut j1 = 0usize;
        let mut k1 = 0usize;
        for (i2, j2, k2) in blocks {
            if i1 + k1 == i2 && j1 + k1 == j2 {
                k1 += k2;
            } else {
                if k1 > 0 {
                    collapsed.push((i1, j1, k1));
                }
                i1 = i2;
                j1 = j2;
                k1 = k2;
            }
        }
        if k1 > 0 {
            collapsed.push((i1, j1, k1));
        }
        collapsed.push((la, lb, 0));
        collapsed
    }

    fn ratio(&self) -> f64 {
        let matches: usize = self.matching_blocks().iter().map(|block| block.2).sum();
        2.0 * (matches as f64) / ((self.a.len() + self.b.len()) as f64)
    }
}

/// Port of `ratio` (`onlinefix.py:196`).
pub fn ratio(want: String, got: String) -> Result<f64, String> {
    let left = normalize_title(&want);
    let right = normalize_title(&got);
    if left.is_empty() || right.is_empty() {
        return Ok(0.0);
    }
    Ok(SequenceMatcher::new(&left, &right).ratio())
}

fn hit_value(title: &str, url: &str, ratio: f64) -> Value {
    object_value("Hit", json!({"title": title, "url": url, "ratio": ratio}))
}

/// Port of `search_hits` (`onlinefix.py:205`).
pub fn search_hits(html: String, name: String) -> Result<Vec<serde_json::Value>, String> {
    let base = format!("{BASE}/");
    let mut seen: Vec<(String, String, f64)> = Vec::new();
    let mut index_by_url: HashMap<String, usize> = HashMap::new();
    for (href, text) in anchor_pairs(&html)? {
        if !href.contains("/games/") {
            continue;
        }
        let joined = url_join(&base, &href);
        let url = match joined.split_once('#') {
            Some((before, _)) => before.to_string(),
            None => joined,
        };
        match index_by_url.get(&url).copied() {
            Some(index) => {
                if text.chars().count() > seen[index].0.chars().count() {
                    let score = ratio(name.clone(), text.clone())?;
                    seen[index] = (text, url, score);
                }
            }
            None => {
                let score = ratio(name.clone(), text.clone())?;
                let position = seen.len();
                index_by_url.insert(url.clone(), position);
                seen.push((text, url, score));
            }
        }
    }
    Ok(seen
        .into_iter()
        .map(|(title, url, score)| hit_value(&title, &url, score))
        .collect())
}

fn hit_marker(map: &Map<String, Value>) -> Option<&Map<String, Value>> {
    if map.get("$object").and_then(Value::as_str) == Some("Hit") {
        return Some(map);
    }
    if map.len() == 1
        && let Some(Value::Object(inner)) = map.get("$object")
        && inner.get("$object").and_then(Value::as_str) == Some("Hit")
    {
        return Some(inner);
    }
    None
}

fn hit_attrs(value: &Value) -> Result<Map<String, Value>, String> {
    match value {
        Value::Object(map) => {
            if let Some(marker) = hit_marker(map) {
                match marker.get("attrs") {
                    Some(Value::Object(attrs)) => Ok(attrs.clone()),
                    _ => Err("AttributeError: 'dict' object has no attribute 'ratio'".to_string()),
                }
            } else {
                Err("AttributeError: 'dict' object has no attribute 'ratio'".to_string())
            }
        }
        other => Err(format!(
            "AttributeError: '{}' object has no attribute 'ratio'",
            json_type(other)
        )),
    }
}

/// Port of `best` (`onlinefix.py:243`).
pub fn best(
    hits: Vec<serde_json::Value>,
    name: String,
) -> Result<Option<serde_json::Value>, String> {
    let name_given = !name.is_empty();
    let mut scored: Vec<(&Value, f64)> = Vec::new();
    for hit in &hits {
        let attrs = hit_attrs(hit)?;
        let value = hit_ratio_from_map_from_attrs(&attrs)?;
        if !name_given || value != 0.0 {
            scored.push((hit, value));
        }
    }
    if scored.is_empty() {
        return Ok(None);
    }
    let mut winner = 0usize;
    for index in 1..scored.len() {
        if scored[index].1 > scored[winner].1 {
            winner = index;
        }
    }
    if scored[winner].1 >= MATCH_THRESHOLD {
        let attrs = hit_attrs(scored[winner].0)?;
        return Ok(Some(object_value("Hit", Value::Object(attrs))));
    }
    Ok(None)
}

fn marker_floats(value: &Value) -> Option<f64> {
    let Value::Object(map) = value else {
        return None;
    };
    if map.len() != 1 {
        return None;
    }
    if let Some(Value::String(text)) = map.get("$num") {
        return Some(match text.as_str() {
            "NaN" => f64::NAN,
            "Infinity" => f64::INFINITY,
            "-Infinity" => f64::NEG_INFINITY,
            "-0" => -0.0,
            _ => 0.0,
        });
    }
    if let Some(Value::String(text)) = map.get("$float") {
        return text.parse::<f64>().ok();
    }
    None
}

fn hit_ratio_from_map_from_attrs(attrs: &Map<String, Value>) -> Result<f64, String> {
    match attrs.get("ratio") {
        None => Ok(0.0),
        Some(Value::Number(number)) => Ok(number.as_f64().unwrap_or(0.0)),
        Some(Value::Bool(flag)) => Ok(if *flag { 1.0 } else { 0.0 }),
        Some(Value::Null) => Ok(0.0),
        Some(value @ Value::Object(_)) if marker_floats(value).is_some() => {
            Ok(marker_floats(value).unwrap_or(0.0))
        }
        Some(other) => Err(format!(
            "TypeError: '{}' object cannot be interpreted as a number",
            json_type(other)
        )),
    }
}

/// Port of `fix_link` (`onlinefix.py:251`).
pub fn fix_link(html: String, page_url: String) -> Result<String, String> {
    let needle = DOWNLOAD_TEXT.to_lowercase();
    for (href, text) in anchor_pairs(&html)? {
        if text.to_lowercase().contains(&needle) {
            return Ok(url_join(&page_url, &href));
        }
    }
    Ok(String::new())
}

/// Port of `listing_links` (`onlinefix.py:263`).
pub fn listing_links(html: String, url: String) -> Result<serde_json::Value, String> {
    let mut dirs: Vec<Value> = Vec::new();
    let mut files: Vec<Value> = Vec::new();
    for (href, _text) in anchor_pairs(&html)? {
        if href.starts_with("..") {
            continue;
        }
        let target = url_join(&url, &href);
        let path = url_path_lower(&target);
        if path.ends_with('/') {
            dirs.push(Value::String(target));
        } else if path.ends_with(ARCHIVE_SUFFIXES.0)
            || path.ends_with(ARCHIVE_SUFFIXES.1)
            || path.ends_with(ARCHIVE_SUFFIXES.2)
        {
            files.push(Value::String(target));
        }
    }
    Ok(tuple_value(vec![Value::Array(dirs), Value::Array(files)]))
}

fn path_argument(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Object(map) if map.len() == 1 => match map.get("$path") {
            Some(Value::String(text)) => Ok(text.clone()),
            Some(Value::Object(inner)) => match inner.get("$bytes") {
                Some(Value::Array(bytes)) => {
                    let raw: Vec<u8> = bytes
                        .iter()
                        .filter_map(Value::as_u64)
                        .map(|byte| byte as u8)
                        .collect();
                    Ok(String::from_utf8_lossy(&raw).into_owned())
                }
                _ => Err(path_type_error("dict")),
            },
            _ => Err(path_type_error("dict")),
        },
        other => Err(path_type_error(json_type(other))),
    }
}

fn path_type_error(kind: &str) -> String {
    format!(
        "TypeError: argument should be a str or an os.PathLike object where __fspath__ returns a str, not '{kind}'"
    )
}

/// Port of `applied` (`onlinefix.py:521`).
pub fn applied(game_dir: serde_json::Value) -> Result<bool, String> {
    let directory = path_argument(&game_dir)?;
    let candidate = PathBuf::from(directory).join(MARKER);
    Ok(candidate.is_file())
}

// --------------------------------------------------------------------- the web

pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36";
pub const TIMEOUT: f64 = 30.0;
pub const ATTEMPTS: usize = 3;

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub data: Option<Vec<u8>>,
    pub timeout: f64,
}

#[derive(Debug, Clone, Default)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub final_url: String,
    pub content_type: String,
    pub content_length: Option<u64>,
    pub set_cookies: Vec<String>,
}

pub trait Transport {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, String>;
}

fn url_host(url: &str) -> String {
    let after = url.split_once("://").map_or(url, |(_, rest)| rest);
    after
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn parse_charset(content_type: &str) -> String {
    let lowered = content_type.to_lowercase();
    if let Some((_, rest)) = lowered.split_once("charset=") {
        return rest
            .split([';', ' ', '\t', '\r', '\n'])
            .next()
            .unwrap_or("")
            .trim_matches('"')
            .to_string();
    }
    String::new()
}

fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

type Jar = Mutex<Vec<(String, Vec<(String, String)>)>>;

pub struct UreqTransport {
    jar: Jar,
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqTransport {
    pub fn new() -> Self {
        Self {
            jar: Mutex::new(Vec::new()),
        }
    }

    fn cookie_header(&self, host: &str) -> Option<String> {
        let jar = self.jar.lock().ok()?;
        let (_, cookies) = jar.iter().find(|(key, _)| key == host)?;
        if cookies.is_empty() {
            return None;
        }
        Some(
            cookies
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }

    fn store_cookies(&self, host: &str, values: &[String]) {
        let Ok(mut jar) = self.jar.lock() else {
            return;
        };
        if !jar.iter().any(|(key, _)| key == host) {
            jar.push((host.to_string(), Vec::new()));
        }
        let Some((_, entry)) = jar.iter_mut().find(|(key, _)| key == host) else {
            return;
        };
        for raw in values {
            let first = raw.split(';').next().unwrap_or("").trim();
            let Some((name, value)) = first.split_once('=') else {
                continue;
            };
            let name = name.trim().to_string();
            let value = value.trim().to_string();
            if let Some(existing) = entry.iter_mut().find(|(key, _)| *key == name) {
                existing.1 = value;
            } else {
                entry.push((name, value));
            }
        }
    }
}

impl Transport for UreqTransport {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        let mut url = request.url.clone();
        let mut method = request.method.clone();
        let mut data = request.data.clone();
        let mut redirects = 0usize;
        loop {
            let host = url_host(&url);
            let mut headers = request.headers.clone();
            let has_cookie = headers
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case("cookie"));
            if !has_cookie && let Some(cookie) = self.cookie_header(&host) {
                headers.push(("Cookie".to_string(), cookie));
            }
            let tls = ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build();
            let config = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs_f64(request.timeout.max(0.1))))
                .http_status_as_error(false)
                .max_redirects(0)
                .proxy(ureq::Proxy::try_from_env())
                .tls_config(tls)
                .build();
            let agent: ureq::Agent = config.into();
            let outcome = if method.eq_ignore_ascii_case("POST") {
                let mut builder = agent.post(&url);
                for (key, value) in &headers {
                    builder = builder.header(key.as_str(), value.as_str());
                }
                builder.send(data.clone().unwrap_or_default())
            } else {
                let mut builder = agent.get(&url);
                for (key, value) in &headers {
                    builder = builder.header(key.as_str(), value.as_str());
                }
                builder.call()
            };
            let mut response = match outcome {
                Ok(response) => response,
                Err(error) => return Err(format!("URLError: {error}")),
            };
            let status = response.status().as_u16();
            let content_type = response
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_string();
            let content_length = response
                .headers()
                .get("content-length")
                .and_then(|value| value.to_str().ok())
                .and_then(|text| text.trim().parse::<u64>().ok());
            let set_cookies: Vec<String> = response
                .headers()
                .get_all("set-cookie")
                .iter()
                .filter_map(|value| value.to_str().ok())
                .map(str::to_string)
                .collect();
            self.store_cookies(&host, &set_cookies);
            let location = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            if matches!(status, 301..=303 | 307 | 308)
                && let Some(location) = location
                && redirects < 10
            {
                url = url_join(&url, &location);
                if matches!(status, 301..=303) && method.eq_ignore_ascii_case("POST") {
                    method = "GET".to_string();
                    data = None;
                }
                redirects += 1;
                continue;
            }
            let body = response
                .body_mut()
                .with_config()
                .limit(u64::MAX)
                .read_to_vec()
                .map_err(|error| format!("OSError: {error}"))?;
            return Ok(HttpResponse {
                status,
                body,
                final_url: url,
                content_type,
                content_length,
                set_cookies,
            });
        }
    }
}

/// Port of `opener` (`onlinefix.py:116`).
pub fn opener() -> UreqTransport {
    UreqTransport::new()
}

/// Port of `_request` (`onlinefix.py:130`).
pub fn request(url: &str, referer: &str, data: Option<Vec<u8>>) -> HttpRequest {
    let mut headers: Vec<(String, String)> = vec![
        ("User-Agent".to_string(), UA.to_string()),
        ("Accept-Language".to_string(), "ru,en;q=0.8".to_string()),
    ];
    if !referer.is_empty() {
        headers.push(("Referer".to_string(), referer.to_string()));
    }
    if data.is_some() {
        headers.push((
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        ));
    }
    HttpRequest {
        method: if data.is_some() {
            "POST".to_string()
        } else {
            "GET".to_string()
        },
        url: url.to_string(),
        headers,
        data,
        timeout: TIMEOUT,
    }
}

pub fn fetch_with_sleep(
    transport: &dyn Transport,
    url: &str,
    referer: &str,
    data: Option<Vec<u8>>,
    timeout: f64,
    attempts: usize,
    sleep: &mut dyn FnMut(f64),
) -> Result<(String, String), String> {
    let mut last = String::new();
    for attempt in 0..attempts {
        let mut req = request(url, referer, data.clone());
        req.timeout = timeout;
        match transport.send(&req) {
            Ok(response) => {
                if response.status >= 400 {
                    last = format!(
                        "HTTPError: HTTP Error {}: {}",
                        response.status,
                        status_reason(response.status)
                    );
                } else {
                    let charset = parse_charset(&response.content_type);
                    let text = decode(response.body, charset)?;
                    let final_url = if response.final_url.is_empty() {
                        url.to_string()
                    } else {
                        response.final_url
                    };
                    return Ok((text, final_url));
                }
            }
            Err(error) => last = error,
        }
        if attempt + 1 < attempts {
            sleep(1.5 * (attempt + 1) as f64);
        }
    }
    Err(format!("could not fetch {url} ({last})"))
}

/// Port of `fetch` (`onlinefix.py:160`) with an injected transport.
pub fn fetch_with(
    transport: &dyn Transport,
    url: &str,
    referer: &str,
    data: Option<Vec<u8>>,
    timeout: f64,
    attempts: usize,
) -> Result<(String, String), String> {
    let mut sleep = |seconds: f64| {
        if seconds > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(seconds));
        }
    };
    fetch_with_sleep(transport, url, referer, data, timeout, attempts, &mut sleep)
}

/// Port of `fetch` (`onlinefix.py:160`).
pub fn fetch(url: &str, referer: &str, data: Option<Vec<u8>>) -> Result<(String, String), String> {
    let transport = opener();
    fetch_with(&transport, url, referer, data, TIMEOUT, ATTEMPTS)
}

/// Port of `Hit` (`onlinefix.py:80`).
#[derive(Debug, Clone, Default)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub ratio: f64,
}

impl Hit {
    pub fn to_dict(&self) -> Value {
        json!({
            "title": self.title,
            "url": self.url,
            "ratio": (self.ratio * 1000.0).round() / 1000.0,
        })
    }
}

fn hit_from_value(value: &Value) -> Option<Hit> {
    let Value::Object(map) = value else {
        return None;
    };
    if map.get("$object").and_then(Value::as_str) != Some("Hit") {
        return None;
    }
    let attrs = map.get("attrs")?.as_object()?;
    Some(Hit {
        title: attrs
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        url: attrs
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        ratio: attrs.get("ratio").and_then(Value::as_f64).unwrap_or(0.0),
    })
}

/// Port of `search` (`onlinefix.py:225`) with an injected transport.
pub fn search_with(transport: &dyn Transport, name: &str) -> Result<Vec<Hit>, String> {
    let fields = [
        ("do", "search"),
        ("subaction", "search"),
        ("search_start", "0"),
        ("full_search", "0"),
        ("result_from", "1"),
        ("story", name),
    ];
    let body = encode_form_cp1251(&fields)?;
    let url = format!("{BASE}/index.php?do=search");
    let (text, _) = fetch_with(transport, &url, "", Some(body), TIMEOUT, ATTEMPTS)?;
    let hits = search_hits(text, name.to_string())?;
    Ok(hits.iter().filter_map(hit_from_value).collect())
}

/// Port of `search` (`onlinefix.py:225`).
pub fn search(name: &str) -> Result<Vec<Hit>, String> {
    let transport = opener();
    search_with(&transport, name)
}

fn best_hit(hits: &[Hit], name: &str) -> Option<Hit> {
    let scored: Vec<&Hit> = hits
        .iter()
        .filter(|hit| name.is_empty() || hit.ratio != 0.0)
        .collect();
    if scored.is_empty() {
        return None;
    }
    let mut winner = scored[0];
    for hit in &scored[1..] {
        if hit.ratio > winner.ratio {
            winner = hit;
        }
    }
    if winner.ratio >= MATCH_THRESHOLD {
        Some(winner.clone())
    } else {
        None
    }
}

fn split_listing(value: &Value) -> (Vec<String>, Vec<String>) {
    let Some(items) = value.get("$tuple").and_then(Value::as_array) else {
        return (Vec::new(), Vec::new());
    };
    let dirs = items
        .first()
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let files = items
        .get(1)
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    (dirs, files)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn url_last_segment(url: &str) -> String {
    let trimmed = url.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or("").to_string()
}

fn is_fix_folder(url: &str) -> bool {
    let name = percent_decode(&url_last_segment(url));
    let lowered = name.to_lowercase();
    lowered.contains("fix") || lowered.contains("repair")
}

#[allow(clippy::too_many_arguments)]
fn walk_archive(
    transport: &dyn Transport,
    url: &str,
    level: usize,
    depth: usize,
    seen: &mut std::collections::HashSet<String>,
    emit: &mut dyn FnMut(&str),
) -> Result<String, String> {
    if seen.contains(url) || level > depth {
        return Ok(String::new());
    }
    seen.insert(url.to_string());
    let (html, final_url) = fetch_with(transport, url, "", None, TIMEOUT, ATTEMPTS)?;
    let value = listing_links(html, final_url)?;
    let (dirs, files) = split_listing(&value);
    let preferred: Vec<String> = dirs
        .iter()
        .filter(|dir| is_fix_folder(dir))
        .cloned()
        .collect();
    for child in &preferred {
        let hit = walk_archive(transport, child, level + 1, depth, seen, emit)?;
        if !hit.is_empty() {
            return Ok(hit);
        }
    }
    if !files.is_empty() && (level > 0 || dirs.is_empty()) {
        let mut sorted = files;
        sorted.sort();
        return Ok(sorted.into_iter().next().unwrap_or_default());
    }
    if preferred.is_empty() {
        for child in &dirs {
            let hit = walk_archive(transport, child, level + 1, depth, seen, emit)?;
            if !hit.is_empty() {
                return Ok(hit);
            }
        }
    }
    emit(&format!(
        "no archive at {url}; {} subfolder(s) checked",
        dirs.len()
    ));
    Ok(String::new())
}

/// Port of `find_archive` (`onlinefix.py:284`) with an injected transport.
pub fn find_archive_with(
    transport: &dyn Transport,
    start_url: &str,
    depth: usize,
    emit: &mut dyn FnMut(&str),
) -> Result<String, String> {
    let mut seen = std::collections::HashSet::new();
    let found = walk_archive(transport, start_url, 0, depth, &mut seen, emit)?;
    if found.is_empty() {
        return Err(format!("no .rar/.zip/.7z archive under {start_url}"));
    }
    Ok(found)
}

/// Port of `find_archive` (`onlinefix.py:284`).
pub fn find_archive(start_url: &str, depth: usize) -> Result<String, String> {
    let transport = opener();
    let mut emit = |_line: &str| {};
    find_archive_with(&transport, start_url, depth, &mut emit)
}

fn download_with_sleep(
    transport: &dyn Transport,
    url: &str,
    dest: &Path,
    referer: &str,
    emit: &mut dyn FnMut(&str),
    sleep: &mut dyn FnMut(f64),
) -> Result<PathBuf, String> {
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| format!("OSError: {error}"))?;
    }
    let mut last = String::new();
    for attempt in 0..ATTEMPTS {
        let req = request(url, referer, None);
        match transport.send(&req) {
            Ok(response) => {
                if response.status >= 400 {
                    last = format!(
                        "HTTPError: HTTP Error {}: {}",
                        response.status,
                        status_reason(response.status)
                    );
                } else {
                    let total = response.content_length.unwrap_or(0);
                    let mut done: u64 = 0;
                    let write_result: Result<(), String> = (|| {
                        let mut handle =
                            fs::File::create(dest).map_err(|error| format!("OSError: {error}"))?;
                        for block in response.body.chunks(1 << 20) {
                            handle
                                .write_all(block)
                                .map_err(|error| format!("OSError: {error}"))?;
                            done += block.len() as u64;
                            if let Some(percent) = (done * 100).checked_div(total) {
                                emit(&format!(
                                    "  {percent}% ({}/{} MiB)",
                                    done >> 20,
                                    total >> 20
                                ));
                            }
                        }
                        Ok(())
                    })();
                    match write_result {
                        Err(error) => last = error,
                        Ok(()) => {
                            let size = fs::metadata(dest).ok().map(|meta| meta.len()).unwrap_or(0);
                            if size > 0 {
                                return Ok(dest.to_path_buf());
                            }
                            last = "empty response".to_string();
                        }
                    }
                }
            }
            Err(error) => last = error,
        }
        if attempt + 1 < ATTEMPTS {
            sleep(2.0 * (attempt + 1) as f64);
        }
    }
    let _ = fs::remove_file(dest);
    Err(format!("download failed after {ATTEMPTS} attempts: {last}"))
}

/// Port of `download` (`onlinefix.py:326`) with an injected transport.
pub fn download_with(
    transport: &dyn Transport,
    url: &str,
    dest: &Path,
    referer: &str,
    emit: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let mut sleep = |seconds: f64| {
        if seconds > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(seconds));
        }
    };
    download_with_sleep(transport, url, dest, referer, emit, &mut sleep)
}

/// Port of `download` (`onlinefix.py:326`).
pub fn download(
    url: &str,
    dest: &Path,
    referer: &str,
    emit: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let transport = opener();
    download_with(&transport, url, dest, referer, emit)
}

// ------------------------------------------------------------------ extraction

const UNPACKERS: [(&str, &[&str]); 2] = [
    (
        "7z",
        &[
            r"C:\Program Files\7-Zip\7z.exe",
            r"C:\Program Files (x86)\7-Zip\7z.exe",
        ],
    ),
    (
        "unrar",
        &[
            r"C:\Program Files\WinRAR\UnRAR.exe",
            r"C:\Program Files (x86)\WinRAR\UnRAR.exe",
        ],
    ),
];

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.is_file()
        && path
            .metadata()
            .map(|meta| meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let with_exe = dir.join(format!("{name}.exe"));
            if is_executable(&with_exe) {
                return Some(with_exe);
            }
        }
    }
    None
}

/// Port of `unpacker` (`onlinefix.py:361`).
pub fn unpacker() -> Result<(String, PathBuf), String> {
    for (name, candidates) in UNPACKERS {
        for candidate in candidates {
            let path = PathBuf::from(candidate);
            if path.is_file() {
                return Ok((name.to_string(), path));
            }
        }
        if let Some(found) = which(name) {
            return Ok((name.to_string(), found));
        }
    }
    let looked = UNPACKERS
        .iter()
        .flat_map(|(_, paths)| paths.iter().copied())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "no extractor is installed, so the fix archive cannot be opened. Install 7-Zip or WinRAR (looked in {looked})."
    ))
}

fn extract_zip(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(|error| format!("OSError: {error}"))?;
    let mut bundle = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
    let password = ARCHIVE_PASSWORD.as_bytes();
    for index in 0..bundle.len() {
        let mut entry = bundle
            .by_index_with_options(index, zip::ZipReadOptions::new().password(Some(password)))
            .map_err(|error| error.to_string())?;
        let name = entry.mangled_name().map_err(|error| error.to_string())?;
        let target = dest.join(name);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|error| format!("OSError: {error}"))?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|error| format!("OSError: {error}"))?;
            }
            let mut out = fs::File::create(&target).map_err(|error| format!("OSError: {error}"))?;
            io::copy(&mut entry, &mut out).map_err(|error| format!("OSError: {error}"))?;
        }
    }
    Ok(())
}

fn tail_line(stdout: &[u8], stderr: &[u8]) -> String {
    let stderr_text = String::from_utf8_lossy(stderr);
    let stdout_text = String::from_utf8_lossy(stdout);
    let source = if stderr_text.trim().is_empty() {
        stdout_text
    } else {
        stderr_text
    };
    source.trim().lines().last().unwrap_or("").to_string()
}

/// Port of `extract` (`onlinefix.py:376`).
pub fn extract(archive: &Path, dest: &Path) -> Result<String, String> {
    fs::create_dir_all(dest).map_err(|error| format!("OSError: {error}"))?;
    let suffix = archive
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if suffix == "zip" {
        if !archive.is_file() {
            return Err(format!(
                "FileNotFoundError: [Errno 2] No such file or directory: '{}'",
                archive.display()
            ));
        }
        if extract_zip(archive, dest).is_ok() {
            return Ok("zipfile".to_string());
        }
    }
    let (name, tool) = unpacker()?;
    let dest_text = dest.to_string_lossy().to_string();
    let argv: Vec<String> = if name == "7z" {
        vec![
            tool.to_string_lossy().to_string(),
            "x".to_string(),
            "-y".to_string(),
            format!("-p{ARCHIVE_PASSWORD}"),
            format!("-o{dest_text}"),
            archive.to_string_lossy().to_string(),
        ]
    } else {
        vec![
            tool.to_string_lossy().to_string(),
            "x".to_string(),
            "-y".to_string(),
            format!("-p{ARCHIVE_PASSWORD}"),
            archive.to_string_lossy().to_string(),
            format!("{dest_text}{}", std::path::MAIN_SEPARATOR),
        ]
    };
    let done = no_window(Command::new(&argv[0])) // SPAWNS: onlinefix.py:361 runs the external 7z/unrar extractor
        .args(&argv[1..])
        .output()
        .map_err(|error| format!("OSError: {error}"))?;
    if !done.status.success() {
        let code = done.status.code().unwrap_or(1);
        let last = tail_line(&done.stdout, &done.stderr);
        let detail = if last.is_empty() {
            format!("exit {code}")
        } else {
            last
        };
        let file_name = archive
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        return Err(format!("{name} could not open {file_name}: {detail}"));
    }
    Ok(name)
}

// ----------------------------------------------------------------------- apply

fn collect_named(dir: &Path, name: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let file_name = entry.file_name();
        if file_name.to_string_lossy() == name {
            out.push(path.clone());
        }
        if path.is_dir() {
            collect_named(&path, name, out);
        }
    }
}

fn relative_string(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .to_string()
}

/// Port of `remove_star` (`onlinefix.py:403`).
pub fn remove_star(game_dir: &Path) -> Result<Vec<String>, String> {
    let root = game_dir;
    let mut removed: Vec<String> = Vec::new();
    let mut cleared: Vec<PathBuf> = Vec::new();
    for name in [
        "steam_api.dll.bak",
        "steam_api64.dll.bak",
        "libsteam_api.so.bak",
        "libsteam_api.dylib.bak",
    ] {
        let mut backups = Vec::new();
        collect_named(root, name, &mut backups);
        for backup in backups {
            if !backup.is_file() {
                continue;
            }
            let file_name = backup
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let original = backup.with_file_name(&file_name[..file_name.len().saturating_sub(4)]);
            fs::copy(&backup, &original).map_err(|error| format!("OSError: {error}"))?;
            let _ = fs::remove_file(&backup);
            if let Some(parent) = backup.parent()
                && !cleared.contains(&parent.to_path_buf())
            {
                cleared.push(parent.to_path_buf());
            }
            removed.push(relative_string(root, &backup));
        }
    }
    let mut stars = Vec::new();
    collect_named(root, "STAR", &mut stars);
    for folder in stars {
        if folder.is_dir() {
            let _ = fs::remove_dir_all(&folder);
            removed.push(relative_string(root, &folder));
        }
    }
    for folder in cleared {
        let stray = folder.join("steam_appid.txt");
        if stray.is_file() {
            let _ = fs::remove_file(&stray);
            removed.push(relative_string(root, &stray));
        }
    }
    for name in ["Launch.bat", "launch.sh"] {
        let mut scripts = Vec::new();
        collect_named(root, name, &mut scripts);
        for script in scripts {
            if script.is_file() {
                let _ = fs::remove_file(&script);
                removed.push(relative_string(root, &script));
            }
        }
    }
    Ok(removed)
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

/// Port of `merge` (`onlinefix.py:437`).
pub fn merge(source: &Path, game_dir: &Path, dry_run: bool) -> Result<Vec<String>, String> {
    let root = game_dir;
    let mut items = Vec::new();
    collect_files(source, &mut items);
    items.sort();
    let mut written: Vec<String> = Vec::new();
    let root_value = serde_json::Value::String(root.to_string_lossy().to_string());
    for item in items {
        let relative = item
            .strip_prefix(source)
            .map_err(|error| format!("ValueError: {error}"))?
            .to_path_buf();
        let target = root.join(&relative);
        let relative_text = relative.to_string_lossy().to_string();
        let target_value = serde_json::Value::String(target.to_string_lossy().to_string());
        let checked = safepath_rs::port::require(
            root_value.clone(),
            target_value,
            format!("the fix's {relative_text}"),
        )?;
        let checked = native_path(&checked);
        if dry_run {
            written.push(relative_text);
            continue;
        }
        if let Some(parent) = checked.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|error| format!("OSError: {error}"))?;
        }
        fs::copy(&item, &checked).map_err(|error| format!("OSError: {error}"))?;
        written.push(relative_text);
    }
    Ok(written)
}

/// Port of `Result` (`onlinefix.py:91`).
#[derive(Debug, Clone, Default)]
pub struct InstallResult {
    pub ok: bool,
    pub title: String,
    pub page: String,
    pub archive: String,
    pub tool: String,
    pub written: Vec<String>,
    pub removed: Vec<String>,
    pub marker: String,
    pub reason: String,
    pub dry_run: bool,
}

impl InstallResult {
    pub fn to_dict(&self) -> Value {
        json!({
            "ok": self.ok,
            "title": self.title,
            "page": self.page,
            "archive": self.archive,
            "tool": self.tool,
            "written": self.written,
            "removed": self.removed,
            "marker": self.marker,
            "reason": self.reason,
            "dry_run": self.dry_run,
        })
    }
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Result<Self, String> {
        use std::time::{SystemTime, UNIX_EPOCH};
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("{prefix}{}-{stamp}", std::process::id()));
        fs::create_dir_all(&path).map_err(|error| format!("OSError: {error}"))?;
        Ok(Self { path })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn url_path_name(url: &str) -> String {
    let after = url.split_once("://").map_or(url, |(_, rest)| rest);
    let without_fragment = after.split('#').next().unwrap_or(after);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let path = match without_query.split_once('/') {
        Some((_, rest)) => rest,
        None => "",
    };
    url_last_segment(path)
}

/// Port of `install` (`onlinefix.py:461`) with an injected transport.
pub fn install_with(
    transport: &dyn Transport,
    game_dir: &Path,
    name: &str,
    dry_run: bool,
    keep: &str,
    emit: &mut dyn FnMut(&str),
) -> Result<InstallResult, String> {
    let root = game_dir;
    if !root.is_dir() {
        return Ok(InstallResult {
            reason: format!("{} is not a directory", root.display()),
            ..InstallResult::default()
        });
    }
    let query = if name.is_empty() {
        root.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    } else {
        name.to_string()
    }
    .trim()
    .to_string();
    let outcome: Result<InstallResult, String> = (|| {
        let hits = search_with(transport, &query)?;
        let Some(winner) = best_hit(&hits, &query) else {
            return Ok(InstallResult {
                reason: format!(
                    "no online-fix match for \"{query}\" ({} result(s))",
                    hits.len()
                ),
                title: query.clone(),
                ..InstallResult::default()
            });
        };
        emit(&format!(
            "match: {} ({:.0}%) {}",
            py_repr(&winner.title),
            winner.ratio * 100.0,
            winner.url
        ));
        let referer = format!("{BASE}/");
        let (page, page_url) =
            fetch_with(transport, &winner.url, &referer, None, TIMEOUT, ATTEMPTS)?;
        let link = fix_link(page, page_url.clone())?;
        if link.is_empty() {
            return Ok(InstallResult {
                reason: format!("no download link on {page_url}"),
                title: winner.title.clone(),
                page: page_url,
                ..InstallResult::default()
            });
        }
        emit(&format!("file host: {link}"));
        let archive_url = find_archive_with(transport, &link, 2, emit)?;
        emit(&format!("archive: {archive_url}"));
        let work = TempDir::new("zaku-onlinefix-")?;
        let archive_name = url_path_name(&archive_url);
        let archive_path = work.path.join(archive_name);
        let archive_referer = url_join(&archive_url, "./");
        let archive = download_with(
            transport,
            &archive_url,
            &archive_path,
            &archive_referer,
            emit,
        )?;
        if !keep.is_empty() {
            let keep_path = PathBuf::from(keep);
            let destination = if keep_path.is_dir() {
                keep_path.join(archive.file_name().unwrap_or_default())
            } else {
                keep_path
            };
            fs::copy(&archive, &destination).map_err(|error| format!("OSError: {error}"))?;
            emit(&format!("kept {keep}"));
        }
        let unpacked = work.path.join("unpacked");
        let tool = extract(&archive, &unpacked)?;
        emit(&format!("unpacked with {tool}"));
        let removed = if dry_run {
            Vec::new()
        } else {
            remove_star(root)?
        };
        let written = merge(&unpacked, root, dry_run)?;
        if written.is_empty() {
            return Ok(InstallResult {
                ok: false,
                title: winner.title,
                page: page_url,
                archive: archive_url,
                tool,
                removed,
                dry_run,
                reason: "the archive unpacked to no files, so there was nothing to apply"
                    .to_string(),
                ..InstallResult::default()
            });
        }
        let mut marker = String::new();
        if !dry_run {
            let marker_text = format!("online-fix.me\n{}\n{archive_url}\n", winner.title);
            let checked = safepath_rs::port::require(
                serde_json::Value::String(root.to_string_lossy().to_string()),
                serde_json::Value::String(root.join(MARKER).to_string_lossy().to_string()),
                "a generated file".to_string(),
            )?;
            let written_marker = native_path(&checked);
            if let Some(parent) = written_marker.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent).map_err(|error| format!("OSError: {error}"))?;
            }
            fs::write(&written_marker, marker_text).map_err(|error| format!("OSError: {error}"))?;
            marker = relative_string(root, &written_marker);
        }
        Ok(InstallResult {
            ok: true,
            title: winner.title,
            page: page_url,
            archive: archive_url,
            tool,
            written,
            removed,
            marker,
            reason: String::new(),
            dry_run,
        })
    })();
    match outcome {
        Ok(result) => Ok(result),
        Err(message) => {
            if message.starts_with("could not fetch ")
                || message.starts_with("no .rar/.zip/.7z archive under ")
                || message.starts_with("download failed after ")
                || message.starts_with("no extractor is installed")
            {
                Ok(InstallResult {
                    reason: message,
                    title: query,
                    ..InstallResult::default()
                })
            } else {
                Err(message)
            }
        }
    }
}

/// Port of `install` (`onlinefix.py:461`).
pub fn install(
    game_dir: &Path,
    name: &str,
    dry_run: bool,
    keep: &str,
    emit: &mut dyn FnMut(&str),
) -> Result<InstallResult, String> {
    let transport = opener();
    install_with(&transport, game_dir, name, dry_run, keep, emit)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Fake {
        responses: RefCell<Vec<Result<HttpResponse, String>>>,
        requests: RefCell<Vec<HttpRequest>>,
    }

    impl Fake {
        fn new(responses: Vec<Result<HttpResponse, String>>) -> Self {
            Self {
                responses: RefCell::new(responses),
                requests: RefCell::new(Vec::new()),
            }
        }
    }

    impl Transport for Fake {
        fn send(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
            self.requests.borrow_mut().push(request.clone());
            let mut remaining = self.responses.borrow_mut();
            if remaining.is_empty() {
                Err("URLError: fake ran out of responses".to_string())
            } else {
                let mut response = remaining.remove(0);
                if let Ok(resp) = &mut response
                    && resp.final_url.is_empty()
                {
                    resp.final_url = request.url.clone();
                }
                response
            }
        }
    }

    fn response(status: u16, body: &[u8]) -> HttpResponse {
        HttpResponse {
            status,
            body: body.to_vec(),
            final_url: String::new(),
            content_type: "text/html; charset=windows-1251".to_string(),
            content_length: Some(body.len() as u64),
            set_cookies: Vec::new(),
        }
    }

    fn cp1251(text: &str) -> Vec<u8> {
        text.chars().filter_map(cp1251_encode_char).collect()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "zaku-onlinefix-test-{name}-{}-{stamp}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cp1251_form_encoding_and_decoding_match() {
        let body = encode_form_cp1251(&[("story", "Тест игра")]).unwrap();
        assert_eq!(
            String::from_utf8(body).unwrap(),
            "story=%D2%E5%F1%F2+%E8%E3%F0%E0"
        );
        assert_eq!(
            decode(cp1251("Привет"), "windows-1251".into()).unwrap(),
            "Привет"
        );
        let decoded = decode(cp1251("Фикс"), String::new()).unwrap();
        assert_eq!(decoded, "Фикс");
    }

    #[test]
    fn search_posts_cp1251_form_and_parses_hits() {
        let html = "<a href=\"/games/Test Game.html\">Test Game</a><a href=\"/games/Other.html\">Other</a>";
        let fake = Fake::new(vec![Ok(response(200, html.as_bytes()))]);
        let hits = search_with(&fake, "Test Game").unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "Test Game");
        assert_eq!(hits[0].url, "https://online-fix.me/games/Test Game.html");
        assert!(hits[0].ratio > 0.99);
        let requests = fake.requests.borrow();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].url, "https://online-fix.me/index.php?do=search");
        assert_eq!(
            requests[0].headers,
            vec![
                ("User-Agent".to_string(), UA.to_string()),
                ("Accept-Language".to_string(), "ru,en;q=0.8".to_string()),
                (
                    "Content-Type".to_string(),
                    "application/x-www-form-urlencoded".to_string()
                ),
            ]
        );
        assert_eq!(
            String::from_utf8(requests[0].data.clone().unwrap()).unwrap(),
            "do=search&subaction=search&search_start=0&full_search=0&result_from=1&story=Test+Game"
        );
    }

    #[test]
    fn fetch_retries_with_the_original_schedule() {
        let fake = Fake::new(vec![
            Ok(response(500, b"")),
            Err("URLError: dropped".into()),
            Ok(response(200, b"ok")),
        ]);
        let mut sleeps = Vec::new();
        {
            let mut sleep = |seconds: f64| sleeps.push(seconds);
            let (text, _) = fetch_with_sleep(
                &fake,
                "https://online-fix.me/x",
                "",
                None,
                TIMEOUT,
                ATTEMPTS,
                &mut sleep,
            )
            .unwrap();
            assert_eq!(text, "ok");
        }
        assert_eq!(sleeps, vec![1.5, 3.0]);
        let failing = Fake::new(vec![Ok(response(404, b"")), Ok(response(404, b""))]);
        let mut sleeps = Vec::new();
        {
            let mut sleep = |seconds: f64| sleeps.push(seconds);
            let error = fetch_with_sleep(
                &failing,
                "https://online-fix.me/x",
                "",
                None,
                TIMEOUT,
                2,
                &mut sleep,
            )
            .unwrap_err();
            assert_eq!(
                error,
                "could not fetch https://online-fix.me/x (HTTPError: HTTP Error 404: Not Found)"
            );
        }
        assert_eq!(sleeps, vec![1.5]);
    }

    #[test]
    fn find_archive_prefers_a_fix_folder_offline() {
        let root_html = "<a href=\"Fix Repair/\">Fix Repair</a><a href=\"game.rar\">game.rar</a>";
        let fix_html = "<a href=\"fix.rar\">fix.rar</a><a href=\"readme.txt\">readme.txt</a>";
        let fake = Fake::new(vec![
            Ok(response(200, root_html.as_bytes())),
            Ok(response(200, fix_html.as_bytes())),
        ]);
        let mut lines = Vec::new();
        {
            let mut emit = |line: &str| lines.push(line.to_string());
            let found =
                find_archive_with(&fake, "https://uploads.online-fix.me/game/", 2, &mut emit)
                    .unwrap();
            assert_eq!(
                found,
                "https://uploads.online-fix.me/game/Fix Repair/fix.rar"
            );
        }
        assert!(lines.is_empty());
        let empty = Fake::new(vec![Ok(response(
            200,
            b"<a href=\"readme.txt\">readme.txt</a>",
        ))]);
        let mut lines = Vec::new();
        {
            let mut emit = |line: &str| lines.push(line.to_string());
            let error =
                find_archive_with(&empty, "https://uploads.online-fix.me/game/", 2, &mut emit)
                    .unwrap_err();
            assert_eq!(
                error,
                "no .rar/.zip/.7z archive under https://uploads.online-fix.me/game/"
            );
        }
        assert!(!lines.is_empty());
    }

    #[test]
    fn download_retries_emits_progress_and_cleans_up() {
        let dir = temp_dir("download");
        let dest = dir.join("fix.zip");
        let fake = Fake::new(vec![Ok(response(500, b"")), Ok(response(200, b"hello"))]);
        let mut lines = Vec::new();
        let mut sleeps = Vec::new();
        {
            let mut emit = |line: &str| lines.push(line.to_string());
            let mut sleep = |seconds: f64| sleeps.push(seconds);
            let got = download_with_sleep(
                &fake,
                "https://uploads.online-fix.me/a/fix.zip",
                &dest,
                "https://uploads.online-fix.me/a/",
                &mut emit,
                &mut sleep,
            )
            .unwrap();
            assert_eq!(got, dest);
        }
        assert_eq!(fs::read(&dest).unwrap(), b"hello");
        assert_eq!(sleeps, vec![2.0]);
        assert_eq!(lines, vec!["  100% (0/0 MiB)".to_string()]);
        let requests = fake.requests.borrow();
        assert!(
            requests[1]
                .headers
                .iter()
                .any(|(k, v)| k == "Referer" && v == "https://uploads.online-fix.me/a/")
        );
        drop(requests);

        let failed_dest = dir.join("empty.zip");
        let failing = Fake::new(vec![
            Ok(response(200, b"")),
            Ok(response(200, b"")),
            Ok(response(200, b"")),
        ]);
        let mut emit = |_line: &str| {};
        let mut sleeps = Vec::new();
        {
            let mut sleep = |seconds: f64| sleeps.push(seconds);
            let error = download_with_sleep(
                &failing,
                "https://uploads.online-fix.me/a/empty.zip",
                &failed_dest,
                "",
                &mut emit,
                &mut sleep,
            )
            .unwrap_err();
            assert_eq!(error, "download failed after 3 attempts: empty response");
        }
        assert_eq!(sleeps, vec![2.0, 4.0]);
        assert!(!failed_dest.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_reads_a_plain_zip_as_zipfile() {
        let dir = temp_dir("zip");
        let archive = dir.join("fix.zip");
        {
            let file = fs::File::create(&archive).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("steam_api64.dll", options).unwrap();
            writer.write_all(b"new dll").unwrap();
            writer.start_file("nested/data.txt", options).unwrap();
            writer.write_all(b"data").unwrap();
            writer.finish().unwrap();
        }
        let out = dir.join("unpacked");
        let tool = extract(&archive, &out).unwrap();
        assert_eq!(tool, "zipfile");
        assert_eq!(fs::read(out.join("steam_api64.dll")).unwrap(), b"new dll");
        assert_eq!(fs::read(out.join("nested/data.txt")).unwrap(), b"data");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_searches_downloads_unpacks_removes_star_and_merges() {
        let dir = temp_dir("install");
        let game = dir.join("Test Game");
        fs::create_dir_all(game.join("STAR")).unwrap();
        fs::write(game.join("steam_api.dll"), b"patched").unwrap();
        fs::write(game.join("steam_api.dll.bak"), b"original").unwrap();
        fs::write(game.join("steam_appid.txt"), b"123").unwrap();
        fs::write(game.join("STAR/readme.txt"), b"x").unwrap();
        fs::write(game.join("Launch.bat"), b"run").unwrap();

        let archive_path = dir.join("fixture.zip");
        {
            let file = fs::File::create(&archive_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("steam_api64.dll", options).unwrap();
            writer.write_all(b"fix dll").unwrap();
            writer.finish().unwrap();
        }
        let archive_bytes = fs::read(&archive_path).unwrap();

        let search_html = cp1251("<a href=\"/games/Test Game.html\">Test Game</a>");
        let page_html =
            cp1251("<a href=\"https://uploads.online-fix.me/root/\">Скачать фикс с сервера</a>");
        let root_listing = b"<a href=\"Fix Repair/\">Fix Repair</a>";
        let fix_listing = b"<a href=\"fix.zip\">fix.zip</a>";
        let fake = Fake::new(vec![
            Ok(response(200, &search_html)),
            Ok(response(200, &page_html)),
            Ok(response(200, root_listing)),
            Ok(response(200, fix_listing)),
            Ok(response(200, &archive_bytes)),
        ]);
        let mut lines = Vec::new();
        let mut emit = |line: &str| lines.push(line.to_string());
        let result = install_with(&fake, &game, "Test Game", false, "", &mut emit).unwrap();
        assert!(result.ok, "reason: {}", result.reason);
        assert_eq!(result.title, "Test Game");
        assert_eq!(
            result.archive,
            "https://uploads.online-fix.me/root/Fix Repair/fix.zip"
        );
        assert_eq!(result.tool, "zipfile");
        assert_eq!(result.written, vec!["steam_api64.dll".to_string()]);
        assert_eq!(result.marker, ".onlinefix_applied");
        assert!(
            result
                .removed
                .iter()
                .any(|item| item.contains("steam_api.dll.bak"))
        );
        assert_eq!(fs::read(game.join("steam_api.dll")).unwrap(), b"original");
        assert_eq!(fs::read(game.join("steam_api64.dll")).unwrap(), b"fix dll");
        assert!(!game.join("STAR").exists());
        assert!(!game.join("Launch.bat").exists());
        assert!(!game.join("steam_appid.txt").exists());
        let marker = fs::read_to_string(game.join(".onlinefix_applied")).unwrap();
        assert_eq!(
            marker,
            "online-fix.me\nTest Game\nhttps://uploads.online-fix.me/root/Fix Repair/fix.zip\n"
        );
        assert_eq!(fake.requests.borrow().len(), 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_refuses_paths_outside_the_game_and_dry_run_writes_nothing() {
        let dir = temp_dir("merge");
        let source = dir.join("src");
        let game = dir.join("game");
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::create_dir_all(&game).unwrap();
        fs::write(source.join("nested/a.txt"), b"a").unwrap();
        let expected = Path::new("nested")
            .join("a.txt")
            .to_string_lossy()
            .to_string();
        let listed = merge(&source, &game, true).unwrap();
        assert_eq!(listed, vec![expected.clone()]);
        assert!(!game.join("nested/a.txt").exists());
        let written = merge(&source, &game, false).unwrap();
        assert_eq!(written, vec![expected]);
        assert_eq!(fs::read(game.join("nested/a.txt")).unwrap(), b"a");
        let _ = fs::remove_dir_all(&dir);
    }
}
