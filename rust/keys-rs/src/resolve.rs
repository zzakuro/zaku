//! Native (no Python) port of the parts of `keys.py` that are not in `port.rs`:
//! the community keydb and ManifestHub loaders, their on-disk caches, and the
//! `resolve` orchestrator.
//!
//! `resolve` accepts an optional `fetch` callback so unit tests stay offline.
//! With `None` it uses a `ureq` client with native-tls, matching the Python
//! urllib request (User-Agent `zaku/1`, 180 s timeout).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::port;

const KEYDB_URLS: [&str; 2] = [
    "https://raw.githubusercontent.com/KoriaPolis/Steam-Depot/main/fallback_depotkeys.json",
    "https://pub-d3ba7941fdf24c2c84da530b93221e1c.r2.dev/fallback_depotkeys.json",
];
const KEYDB_TIMEOUT: u64 = 180;
const MANIFESTHUB_URL: &str =
    "https://raw.githubusercontent.com/SteamAutoCracks/ManifestHub/main/depotkeys.json";
const MANIFESTHUB_TIMEOUT: u64 = 180;
// recorded-literal: keys.py writes this wording when no fallback places are listed
const NO_CONFIG_VDF_ERROR: &str =
    "no config.vdf found; looked in  and the rest -- pass --config-vdf or set ZC_STEAM_CONFIG_VDF";

type Fetch<'a> = Option<&'a dyn Fn(&str, u64) -> Result<(u16, Vec<u8>), String>>;

/// Inputs for `keys.resolve` (`keys.py:523`).
#[derive(Debug, Clone)]
pub struct ResolveInput {
    /// Parsed `LuaPlan` as `keys-rs` takes it today (the encoded `LuaPlan`
    /// object with `keys` and `disabled_keys`).
    pub lua: Option<Value>,
    /// Provider keys file path; `""` when none.
    pub keys_file: String,
    /// `--depotkey`; kept for signature parity with `keys.py` (the caller
    /// applies it through `attach_flag_key` once the depots are known).
    pub depotkey: String,
    /// Depots asked for; decides `missing`, `suspect` and corroboration.
    pub wanted: Vec<i64>,
    /// `config.vdf` hint; `""` uses `ZC_STEAM_CONFIG_VDF`.
    pub config_vdf: String,
    pub use_config_vdf: bool,
    pub use_keydb: bool,
    pub use_manifesthub: bool,
    pub allow_suspect: bool,
}

/// What `resolve` found: the keys with provenance and trust states, plus the
/// suspects and warnings. No key value is ever put in a warning.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolveOutcome {
    pub keys: BTreeMap<i64, String>,
    pub origins: BTreeMap<i64, String>,
    pub states: BTreeMap<i64, String>,
    pub config_vdf_error: String,
    pub missing: Vec<i64>,
    pub suspect: Vec<i64>,
    pub warnings: Vec<String>,
    /// `log.note` lines resolve emits (the key database / ManifestHub source).
    pub notes: Vec<String>,
}

fn home_dir() -> Option<PathBuf> {
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.is_empty()
    {
        return Some(PathBuf::from(profile));
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return Some(PathBuf::from(home));
    }
    let drive = std::env::var("HOMEDRIVE").ok()?;
    let path = std::env::var("HOMEPATH").ok()?;
    if drive.is_empty() && path.is_empty() {
        None
    } else {
        Some(PathBuf::from(format!("{drive}{path}")))
    }
}

fn expanduser_path(text: &str) -> PathBuf {
    if (text == "~" || text.starts_with("~/") || text.starts_with("~\\"))
        && let Some(home) = home_dir()
    {
        if text == "~" {
            return home;
        }
        return home.join(&text[2..]);
    }
    PathBuf::from(text)
}

fn default_cache(name: &str) -> PathBuf {
    let base = home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local")
        .join("share")
        .join("zaku");
    base.join(name)
}

#[cfg(test)]
thread_local! {
    static TEST_KEYDB: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
    static TEST_MANIFESTHUB: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn set_test_paths(keydb: Option<PathBuf>, hub: Option<PathBuf>) {
    TEST_KEYDB.with(|cell| *cell.borrow_mut() = keydb);
    TEST_MANIFESTHUB.with(|cell| *cell.borrow_mut() = hub);
}

/// `keydb_path` (`keys.py:360`): `ZY_KEYDB` or the default cache path.
pub fn keydb_path() -> PathBuf {
    #[cfg(test)]
    if let Some(path) = TEST_KEYDB.with(|cell| cell.borrow().clone()) {
        return path;
    }
    let env = std::env::var("ZY_KEYDB").unwrap_or_default();
    let env = env.trim();
    if !env.is_empty() {
        expanduser_path(env)
    } else {
        default_cache("fallback_depotkeys.json")
    }
}

fn find_config_vdf(hint: &str) -> Option<PathBuf> {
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

/// `manifesthub_path` (`keys.py:439`): `ZY_MANIFESTHUB` or the default cache.
pub fn manifesthub_path() -> PathBuf {
    #[cfg(test)]
    if let Some(path) = TEST_MANIFESTHUB.with(|cell| cell.borrow().clone()) {
        return path;
    }
    let env = std::env::var("ZY_MANIFESTHUB").unwrap_or_default();
    let env = env.trim();
    if !env.is_empty() {
        expanduser_path(env)
    } else {
        default_cache("manifesthub_depotkeys.json")
    }
}

fn empty_dict() -> Value {
    json!({"$dict": []})
}

fn encoded_map(map: &BTreeMap<i64, String>) -> Value {
    let pairs: Vec<Value> = map.iter().map(|(k, v)| json!([k, v])).collect();
    json!({"$dict": pairs})
}

fn decode_int_map(value: &Value) -> BTreeMap<i64, String> {
    let mut out = BTreeMap::new();
    if let Some(pairs) = value.get("$dict").and_then(Value::as_array) {
        for pair in pairs {
            let Some(arr) = pair.as_array() else {
                continue;
            };
            if arr.len() != 2 {
                continue;
            }
            if let (Some(depot), Some(key)) = (arr[0].as_i64(), arr[1].as_str()) {
                out.insert(depot, key.to_string());
            }
        }
    }
    out
}

fn decode_string_map(value: &Value) -> BTreeMap<i64, String> {
    let mut out = BTreeMap::new();
    if let Some(pairs) = value.get("$dict").and_then(Value::as_array) {
        for pair in pairs {
            let Some(arr) = pair.as_array() else {
                continue;
            };
            if arr.len() != 2 {
                continue;
            }
            if let (Some(depot), Some(text)) = (arr[0].as_i64(), arr[1].as_str()) {
                out.insert(depot, text.to_string());
            }
        }
    }
    out
}

fn py_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) => {
            if n.is_f64() {
                "float"
            } else {
                "int"
            }
        }
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn set_attr(res: &mut Value, name: &str, value: Value) {
    if let Some(attrs) = port::resolution_attrs_mut(res) {
        attrs.insert(name.to_string(), value);
    }
}

fn read_lossy(path: &Path) -> Result<String, std::io::Error> {
    let bytes = std::fs::read(path)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn cache_write(cache: &Path, raw: &[u8]) -> Result<(), std::io::Error> {
    if let Some(parent) = cache.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(cache, raw)
}

fn flatten_map(data: &Value) -> BTreeMap<i64, String> {
    port::flatten(data)
        .map(|flat| decode_int_map(&flat))
        .unwrap_or_default()
}

fn ureq_fetch(url: &str, timeout: u64) -> Result<(u16, Vec<u8>), String> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout.max(1))))
        .http_status_as_error(false)
        .tls_config(tls)
        .build();
    let agent: ureq::Agent = config.into();
    let mut response = agent
        .get(url)
        .header("User-Agent", "zaku/1")
        .call()
        .map_err(|err| err.to_string())?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_vec()
        .map_err(|err| err.to_string())?;
    Ok((status, body))
}

fn fetch_url(fetch: Fetch<'_>, url: &str, timeout: u64) -> Result<(u16, Vec<u8>), String> {
    match fetch {
        Some(callback) => callback(url, timeout),
        None => ureq_fetch(url, timeout),
    }
}

fn keydb_load_inner(
    force: bool,
    fetch: Fetch<'_>,
    warnings: &mut Vec<String>,
) -> (BTreeMap<i64, String>, String) {
    let cache = keydb_path();
    let cache_display = cache.display().to_string();
    if cache.is_file() && !force {
        match read_lossy(&cache) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(map)) => {
                    let keys = flatten_map(&Value::Object(map.clone()));
                    return (keys, format!("{cache_display} ({} entries)", map.len()));
                }
                Ok(_) => warnings.push(format!("{cache_display} is not a key map; ignoring it")),
                Err(err) => warnings.push(format!(
                    "{cache_display} could not be read ({err}); will refetch"
                )),
            },
            Err(err) => warnings.push(format!(
                "{cache_display} could not be read ({err}); will refetch"
            )),
        }
    }

    for url in KEYDB_URLS {
        let (status, raw) = match fetch_url(fetch, url, KEYDB_TIMEOUT) {
            Ok(response) => response,
            Err(err) => {
                warnings.push(format!("key database: {url} -> {err}"));
                continue;
            }
        };
        if !(200..300).contains(&status) {
            warnings.push(format!("key database: {url} -> HTTP Error {status}"));
            continue;
        }
        let text = String::from_utf8_lossy(&raw);
        let data: Value = match serde_json::from_str(&text) {
            Ok(data) => data,
            Err(err) => {
                warnings.push(format!(
                    "key database: {url} answered something that is not JSON ({err})"
                ));
                continue;
            }
        };
        let Value::Object(map) = data else {
            warnings.push(format!(
                "key database: {url} answered a {}, not an object",
                py_type_name(&data)
            ));
            continue;
        };
        if let Err(err) = cache_write(&cache, &raw) {
            warnings.push(format!(
                "could not cache the key database at {cache_display}: {err}"
            ));
        }
        let count = map.len();
        let keys = flatten_map(&Value::Object(map));
        return (keys, format!("{url} ({count} entries)"));
    }
    (
        BTreeMap::new(),
        "no key database could be fetched".to_string(),
    )
}

/// `keydb_load` (`keys.py:364`): `(keys, note)`, never raises.
pub fn keydb_load(force: bool, fetch: Fetch<'_>) -> (BTreeMap<i64, String>, String) {
    let mut warnings = Vec::new();
    keydb_load_inner(force, fetch, &mut warnings)
}

/// `_manifesthub_fetch` (`keys.py:443`): one GET of ManifestHub's depotkeys.json.
pub fn manifesthub_fetch(fetch: Fetch<'_>) -> Result<Vec<u8>, String> {
    let (status, raw) = fetch_url(fetch, MANIFESTHUB_URL, MANIFESTHUB_TIMEOUT)?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP Error {status}"));
    }
    Ok(raw)
}

fn manifesthub_load_inner(
    force: bool,
    fetch: Fetch<'_>,
    warnings: &mut Vec<String>,
) -> (BTreeMap<i64, String>, String) {
    let cache = manifesthub_path();
    let cache_display = cache.display().to_string();
    if cache.is_file() && !force {
        match read_lossy(&cache) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(map)) => {
                    let keys = flatten_map(&Value::Object(map.clone()));
                    return (keys, format!("{cache_display} ({} entries)", map.len()));
                }
                Ok(_) => warnings.push(format!("{cache_display} is not a key map; ignoring it")),
                Err(err) => warnings.push(format!(
                    "{cache_display} could not be read ({err}); will refetch"
                )),
            },
            Err(err) => warnings.push(format!(
                "{cache_display} could not be read ({err}); will refetch"
            )),
        }
    }

    let raw = match manifesthub_fetch(fetch) {
        Ok(raw) => raw,
        Err(err) => {
            warnings.push(format!("ManifestHub: {MANIFESTHUB_URL} -> {err}"));
            return (
                BTreeMap::new(),
                format!("could not fetch {MANIFESTHUB_URL}: {err}"),
            );
        }
    };
    let text = String::from_utf8_lossy(&raw);
    let data: Value = match serde_json::from_str(&text) {
        Ok(data) => data,
        Err(err) => {
            warnings.push(format!(
                "ManifestHub: answered something that is not JSON ({err})"
            ));
            return (
                BTreeMap::new(),
                format!("{MANIFESTHUB_URL} answered something that is not JSON: {err}"),
            );
        }
    };
    let Value::Object(map) = data else {
        let ty = py_type_name(&data);
        warnings.push(format!("ManifestHub: answered a {ty}, not an object"));
        return (
            BTreeMap::new(),
            format!("{MANIFESTHUB_URL} answered a {ty}, not an object"),
        );
    };
    if let Err(err) = cache_write(&cache, &raw) {
        warnings.push(format!(
            "could not cache ManifestHub at {cache_display}: {err}"
        ));
    }
    let count = map.len();
    let keys = flatten_map(&Value::Object(map));
    (keys, format!("{MANIFESTHUB_URL} ({count} entries)"))
}

/// `manifesthub_load` (`keys.py:452`): `(keys, note)`, never raises.
pub fn manifesthub_load(force: bool, fetch: Fetch<'_>) -> (BTreeMap<i64, String>, String) {
    let mut warnings = Vec::new();
    manifesthub_load_inner(force, fetch, &mut warnings)
}

/// A minimal text KeyValues reader: quoted or bare tokens, `{}` blocks and
/// `//` comments, matching the grammar `vdf.py` accepts for `config.vdf`.
struct VdfText {
    chars: Vec<char>,
    at: usize,
}

impl VdfText {
    fn new(text: &str) -> Self {
        Self {
            chars: text.trim_start_matches('\u{feff}').chars().collect(),
            at: 0,
        }
    }

    fn skip(&mut self) {
        while self.at < self.chars.len() {
            let c = self.chars[self.at];
            if matches!(c, ' ' | '\t' | '\r' | '\n') {
                self.at += 1;
                continue;
            }
            if c == '/' && self.chars.get(self.at + 1) == Some(&'/') {
                match self.chars[self.at..].iter().position(|&c| c == '\n') {
                    Some(offset) => self.at += offset + 1,
                    None => self.at = self.chars.len(),
                }
                continue;
            }
            break;
        }
    }

    fn peek(&mut self) -> char {
        self.skip();
        if self.at >= self.chars.len() {
            '\0'
        } else {
            self.chars[self.at]
        }
    }

    fn token(&mut self) -> Result<String, String> {
        self.skip();
        if self.at >= self.chars.len() {
            return Err("unexpected end of text".to_string());
        }
        let c = self.chars[self.at];
        if c == '"' {
            self.at += 1;
            let mut out = String::new();
            loop {
                if self.at >= self.chars.len() {
                    return Err("a quoted key or value never closed".to_string());
                }
                let here = self.chars[self.at];
                if here == '\\' && self.at + 1 < self.chars.len() {
                    let next = self.chars[self.at + 1];
                    out.push(match next {
                        'n' => '\n',
                        't' => '\t',
                        '"' => '"',
                        '\\' => '\\',
                        other => other,
                    });
                    self.at += 2;
                    continue;
                }
                if here == '"' {
                    self.at += 1;
                    return Ok(out);
                }
                out.push(here);
                self.at += 1;
            }
        }
        let start = self.at;
        while self.at < self.chars.len()
            && !matches!(self.chars[self.at], ' ' | '\t' | '\r' | '\n' | '{' | '}')
        {
            self.at += 1;
        }
        if self.at == start {
            return Err(format!("unexpected '{c}' at offset {start}"));
        }
        Ok(self.chars[start..self.at].iter().collect())
    }

    fn body(&mut self, top: bool) -> Result<Map<String, Value>, String> {
        let mut out = Map::new();
        loop {
            self.skip();
            if self.at >= self.chars.len() {
                if top {
                    return Ok(out);
                }
                return Err("a block opened with { never closed".to_string());
            }
            if self.peek() == '}' {
                self.at += 1;
                return Ok(out);
            }
            let key = self.token()?;
            if self.peek() == '{' {
                self.at += 1;
                let block = self.body(false)?;
                out.insert(key, Value::Object(block));
            } else {
                out.insert(key, Value::String(self.token()?));
            }
        }
    }
}

fn parse_vdf_text(text: &str) -> Result<Value, String> {
    Ok(Value::Object(VdfText::new(text).body(true)?))
}

fn binary_string(data: &[u8], at: usize) -> Result<(String, usize), String> {
    let end = data[at..]
        .iter()
        .position(|&b| b == 0)
        .map(|offset| at + offset)
        .ok_or_else(|| "a binary KeyValues string never closed".to_string())?;
    Ok((
        String::from_utf8_lossy(&data[at..end]).into_owned(),
        end + 1,
    ))
}

fn parse_vdf_binary(data: &[u8]) -> Result<Value, String> {
    if data.is_empty() {
        return Err("no binary KeyValues data".to_string());
    }
    fn body(data: &[u8], mut at: usize, top: bool) -> Result<(Map<String, Value>, usize), String> {
        let mut out = Map::new();
        loop {
            if at >= data.len() {
                if top {
                    return Ok((out, at));
                }
                return Err("a binary KeyValues block opened with 0x00 never closed".to_string());
            }
            let kind = data[at];
            at += 1;
            if kind == 8 || kind == 11 {
                return Ok((out, at));
            }
            let (name, next) = binary_string(data, at)?;
            at = next;
            match kind {
                0 => {
                    let (block, next) = body(data, at, false)?;
                    at = next;
                    out.insert(name, Value::Object(block));
                }
                1 => {
                    let (value, next) = binary_string(data, at)?;
                    at = next;
                    out.insert(name, Value::String(value));
                }
                5 => {
                    return Err("binary KeyValues type 5 (WideString) is not supported; \
                                nothing in Steam's own files uses it"
                        .to_string());
                }
                2 | 3 | 4 | 6 | 7 | 10 => {
                    let width = if kind == 7 || kind == 10 { 8 } else { 4 };
                    let chunk = data.get(at..at + width).ok_or_else(|| {
                        "a binary KeyValues number ran off the end of the file".to_string()
                    })?;
                    at += width;
                    let value = if kind == 3 {
                        f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]).to_string()
                    } else if width == 8 {
                        let raw = [
                            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6],
                            chunk[7],
                        ];
                        if kind == 7 {
                            u64::from_le_bytes(raw).to_string()
                        } else {
                            i64::from_le_bytes(raw).to_string()
                        }
                    } else {
                        i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]).to_string()
                    };
                    out.insert(name, Value::String(value));
                }
                other => {
                    return Err(format!(
                        "binary KeyValues type {other} is not one this parser knows, and \
                         its length cannot be known, so the file cannot be walked past it; \
                         refusing rather than returning half a tree"
                    ));
                }
            }
        }
    }
    Ok(Value::Object(body(data, 0, true)?.0))
}

fn read_config_vdf(path: &Path, display: &str, warnings: &mut Vec<String>) -> Value {
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(err) => {
            warnings.push(format!("could not read {display}: {err}"));
            return empty_dict();
        }
    };
    let binary = raw[..raw.len().min(4096)].contains(&0);
    let parsed = if binary {
        parse_vdf_binary(&raw)
    } else {
        parse_vdf_text(&String::from_utf8_lossy(&raw))
    };
    match parsed {
        Ok(tree) => {
            let encoding = if binary { "binary" } else { "text" };
            let prepared = json!({"display": display, "encoding": encoding, "tree": tree});
            match port::from_config_vdf(prepared) {
                Ok(out) => out.get("keys").cloned().unwrap_or_else(empty_dict),
                Err(_) => empty_dict(),
            }
        }
        Err(err) => {
            warnings.push(format!("{display} is not readable KeyValues: {err}"));
            empty_dict()
        }
    }
}

/// `keys.resolve` (`keys.py:523`): offer keys from the provider keys file, the
/// lua, `config.vdf`, the community keydb, then corroborate with ManifestHub.
pub fn resolve(input: &ResolveInput, fetch: Fetch<'_>) -> ResolveOutcome {
    let mut res = port::new_resolution();
    let mut warnings: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();

    // 1. a keys file from the provider
    if !input.keys_file.is_empty() {
        let path = expanduser_path(&input.keys_file);
        let display = path.display().to_string();
        let found = match std::fs::read(&path) {
            Ok(raw) => {
                let text = String::from_utf8_lossy(&raw).into_owned();
                port::from_keys_file(text)
                    .map(|value| decode_int_map(&value))
                    .unwrap_or_default()
            }
            Err(err) => {
                warnings.push(format!("could not read {display}: {err}"));
                BTreeMap::new()
            }
        };
        if !found.is_empty() {
            notes.push(format!(
                "depot keys: {} from {}",
                found.len(),
                input.keys_file
            ));
            let offered = encoded_map(&found);
            let _ = port::offer(&mut res, &offered, "provider");
        }
    }

    // 2. the lua
    let lua = port::from_lua(input.lua.clone()).unwrap_or_else(|_| empty_dict());
    let _ = port::offer(&mut res, &lua, "lua");

    // 3. config.vdf
    if input.use_config_vdf {
        let found_path = find_config_vdf(&input.config_vdf);
        match found_path {
            None => {
                let message = if input.config_vdf.is_empty() {
                    NO_CONFIG_VDF_ERROR.to_string()
                } else {
                    format!("no config.vdf at {}", input.config_vdf)
                };
                set_attr(&mut res, "config_vdf_error", Value::String(message));
            }
            Some(path) => {
                let display = path.display().to_string();
                set_attr(&mut res, "config_vdf", Value::String(display.clone()));
                let found = read_config_vdf(&path, &display, &mut warnings);
                let _ = port::offer(&mut res, &found, "config.vdf");
            }
        }
    }

    // 4. the community pool
    if input.use_keydb {
        let (keys, note) = keydb_load_inner(false, fetch, &mut warnings);
        if !keys.is_empty() {
            set_attr(&mut res, "keydb", Value::String(note.clone()));
            set_attr(&mut res, "keydb_entries", json!(keys.len()));
            notes.push(format!("key database: {note}"));
            let offered = encoded_map(&keys);
            let _ = port::offer(&mut res, &offered, "keydb");
        } else {
            set_attr(&mut res, "keydb_error", Value::String(note));
        }
    }

    // 5. a second uploader, to check the pool value rather than replace it.
    let wanted_value = json!(input.wanted);
    let has_candidates = port::has_suspect_candidates(&res, Some(&wanted_value)).unwrap_or(false);
    if input.use_manifesthub && has_candidates {
        let (second, note) = manifesthub_load_inner(false, fetch, &mut warnings);
        if !second.is_empty() {
            set_attr(&mut res, "manifesthub", Value::String(note.clone()));
            set_attr(&mut res, "manifesthub_entries", json!(second.len()));
            notes.push(format!("ManifestHub: {note}"));
            let second_value = encoded_map(&second);
            let _ = port::corroborate(&mut res, second_value, Some(wanted_value.clone()));
        } else {
            set_attr(&mut res, "manifesthub_error", Value::String(note));
        }
    }

    let tail = port::finish_resolution(&mut res, Some(&wanted_value), input.allow_suspect)
        .unwrap_or_default();
    for message in tail {
        if let Some(text) = message.as_str() {
            warnings.push(text.to_string());
        }
    }

    let attrs = port::resolution_attrs(&res).cloned().unwrap_or_default();
    let keys = attrs.get("keys").map(decode_int_map).unwrap_or_default();
    let origins = attrs
        .get("origins")
        .map(decode_string_map)
        .unwrap_or_default();
    let states = attrs
        .get("states")
        .map(decode_string_map)
        .unwrap_or_default();
    let config_vdf_error = attrs
        .get("config_vdf_error")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let missing: Vec<i64> = attrs
        .get("missing")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    let mut wanted_sorted = input.wanted.clone();
    wanted_sorted.sort_unstable();
    wanted_sorted.dedup();
    let suspect: Vec<i64> = wanted_sorted
        .into_iter()
        .filter(|depot| states.get(depot).map(String::as_str) == Some("suspect"))
        .collect();

    ResolveOutcome {
        keys,
        origins,
        states,
        config_vdf_error,
        missing,
        suspect,
        warnings,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "keys-rs-{tag}-{}-{}",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn key(hex: char) -> String {
        hex.to_string().repeat(64)
    }

    fn base_input() -> ResolveInput {
        ResolveInput {
            lua: None,
            keys_file: String::new(),
            depotkey: String::new(),
            wanted: Vec::new(),
            config_vdf: String::new(),
            use_config_vdf: false,
            use_keydb: false,
            use_manifesthub: false,
            allow_suspect: false,
        }
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .join(name)
    }

    #[test]
    fn keys_file_and_lua_precedence() {
        let dir = TempDir::new("keysfile");
        let path = dir.0.join("provider.vdf");
        std::fs::write(
            &path,
            format!(
                "1001;{}\n1002;{}\nnot a line\n",
                key('a'),
                key('b').to_uppercase()
            ),
        )
        .unwrap();
        let lua = json!({
            "$object": "LuaPlan",
            "attrs": {
                "keys": {"$dict": [[
                    1001,
                    {"$object": "DepotKey", "attrs": {"key": key('c'), "encrypted": true, "flag": 1}}
                ]]},
                "disabled_keys": {"$dict": [[
                    1003,
                    {"$object": "DepotKey", "attrs": {"key": key('d'), "encrypted": true, "flag": 1}}
                ]]}
            }
        });
        let mut input = base_input();
        input.keys_file = path.display().to_string();
        input.lua = Some(lua);
        input.wanted = vec![1001, 1002, 1003, 9999];
        let outcome = resolve(&input, None);
        assert_eq!(
            outcome.keys.get(&1001).map(String::as_str),
            Some(key('a').as_str())
        );
        assert_eq!(
            outcome.origins.get(&1001).map(String::as_str),
            Some("provider")
        );
        assert_eq!(
            outcome.keys.get(&1002).map(String::as_str),
            Some(key('b').to_uppercase().as_str())
        );
        assert_eq!(
            outcome.keys.get(&1003).map(String::as_str),
            Some(key('d').as_str())
        );
        assert_eq!(outcome.origins.get(&1003).map(String::as_str), Some("lua"));
        assert_eq!(outcome.states.get(&1003).map(String::as_str), Some("ok"));
        assert_eq!(outcome.missing, vec![9999]);
        assert!(outcome.suspect.is_empty());
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn missing_keys_file_warns_and_continues() {
        let dir = TempDir::new("missingfile");
        let mut input = base_input();
        input.keys_file = dir.0.join("nope.vdf").display().to_string();
        input.wanted = vec![5];
        let outcome = resolve(&input, None);
        assert_eq!(outcome.missing, vec![5]);
        assert_eq!(outcome.warnings.len(), 1);
        assert!(outcome.warnings[0].starts_with("could not read "));
    }

    #[test]
    fn config_vdf_text_and_binary_fixtures() {
        let mut input = base_input();
        input.use_config_vdf = true;
        input.config_vdf = fixture("config_text.vdf").display().to_string();
        input.wanted = vec![2001, 2002, 2006, 3001];
        let outcome = resolve(&input, None);
        assert_eq!(
            outcome.keys.get(&2001).map(String::as_str),
            Some(key('a').as_str())
        );
        assert_eq!(
            outcome.keys.get(&2002).map(String::as_str),
            Some(key('B').as_str())
        );
        assert_eq!(
            outcome.keys.get(&2006).map(String::as_str),
            Some(key('f').as_str())
        );
        assert_eq!(
            outcome.origins.get(&2006).map(String::as_str),
            Some("config.vdf")
        );
        assert_eq!(outcome.states.get(&2001).map(String::as_str), Some("ok"));
        assert_eq!(outcome.missing, vec![3001]);
        assert!(outcome.config_vdf_error.is_empty());

        let mut binary = base_input();
        binary.use_config_vdf = true;
        binary.config_vdf = fixture("config_binary.vdf").display().to_string();
        binary.wanted = vec![3001, 3002, 3999];
        let outcome = resolve(&binary, None);
        assert_eq!(
            outcome.keys.get(&3001).map(String::as_str),
            Some(key('a').as_str())
        );
        assert_eq!(
            outcome.keys.get(&3002).map(String::as_str),
            Some(key('B').as_str())
        );
        assert_eq!(outcome.missing, vec![3999]);
    }

    #[test]
    fn missing_config_vdf_errors_match_python() {
        let mut input = base_input();
        input.use_config_vdf = true;
        input.config_vdf = "/definitely/not/here.vdf".to_string();
        let outcome = resolve(&input, None);
        assert_eq!(
            outcome.config_vdf_error,
            "no config.vdf at /definitely/not/here.vdf"
        );

        let mut auto = base_input();
        auto.use_config_vdf = true;
        let outcome = resolve(&auto, None);
        assert_eq!(
            outcome.config_vdf_error,
            "no config.vdf found; looked in  and the rest -- pass --config-vdf or set ZC_STEAM_CONFIG_VDF"
        );
    }

    #[test]
    fn keydb_cache_and_manifesthub_corroboration() {
        let dir = TempDir::new("cache");
        let keydb = dir.0.join("keydb.json");
        let hub = dir.0.join("hub.json");
        std::fs::copy(fixture("keydb_cache.json"), &keydb).unwrap();
        std::fs::copy(fixture("manifesthub_cache.json"), &hub).unwrap();
        set_test_paths(Some(keydb), Some(hub));
        let called = RefCell::new(Vec::new());
        let fake = |url: &str, timeout: u64| -> Result<(u16, Vec<u8>), String> {
            called.borrow_mut().push((url.to_string(), timeout));
            Err("must not fetch".to_string())
        };
        let mut input = base_input();
        input.use_keydb = true;
        input.use_manifesthub = true;
        input.wanted = vec![4001, 4002, 4006];
        let outcome = resolve(&input, Some(&fake));
        set_test_paths(None, None);

        assert!(called.borrow().is_empty(), "caches answer without a fetch");
        assert_eq!(outcome.keys.len(), 3);
        assert_eq!(
            outcome.origins.get(&4001).map(String::as_str),
            Some("keydb")
        );
        assert_eq!(
            outcome.states.get(&4001).map(String::as_str),
            Some("corroborated")
        );
        assert_eq!(
            outcome.states.get(&4002).map(String::as_str),
            Some("suspect")
        );
        assert_eq!(
            outcome.states.get(&4006).map(String::as_str),
            Some("corroborated")
        );
        assert_eq!(outcome.suspect, vec![4002]);
        assert!(outcome.missing.is_empty());
        assert_eq!(outcome.warnings.len(), 1);
        assert!(
            outcome.warnings[0].contains("ManifestHub disagrees with the community pool for 4002")
        );
        assert!(
            outcome.warnings[0].contains("keeping the community value and treating it as suspect")
        );
    }

    #[test]
    fn keydb_suspect_warning_respects_allow_suspect() {
        let dir = TempDir::new("suspect");
        let keydb = dir.0.join("keydb.json");
        std::fs::write(&keydb, format!("{{\"77\": \"{}\"}}", key('c'))).unwrap();
        set_test_paths(Some(keydb), Some(dir.0.join("absent-hub.json")));
        let fake = |_url: &str, _timeout: u64| -> Result<(u16, Vec<u8>), String> {
            Err("network down".to_string())
        };
        let mut input = base_input();
        input.use_keydb = true;
        input.use_manifesthub = true;
        input.wanted = vec![77];
        let outcome = resolve(&input, Some(&fake));
        assert_eq!(outcome.states.get(&77).map(String::as_str), Some("suspect"));
        assert_eq!(outcome.suspect, vec![77]);
        assert!(outcome.warnings.iter().any(|w| w.contains("ManifestHub: https://raw.githubusercontent.com/SteamAutoCracks/ManifestHub/main/depotkeys.json -> network down")));
        assert!(outcome.warnings.iter().any(|w| w == "depot 77: the only candidate comes from the community key database, which records no provenance. Not using it without --allow-suspect-key."));

        let mut allowed = input.clone();
        allowed.allow_suspect = true;
        let outcome = resolve(&allowed, Some(&fake));
        assert_eq!(outcome.states.get(&77).map(String::as_str), Some("suspect"));
        assert!(
            outcome
                .warnings
                .iter()
                .all(|w| !w.contains("the only candidate"))
        );
        set_test_paths(None, None);
    }

    #[test]
    fn keydb_and_manifesthub_fetch_through_callback() {
        let dir = TempDir::new("fetch");
        let keydb = dir.0.join("new-keydb.json");
        let hub = dir.0.join("new-hub.json");
        set_test_paths(Some(keydb.clone()), Some(hub.clone()));
        let keydb_body = format!(
            "{{\"88\": \"{}\", \"89\": {{\"key\": \"{}\"}}, \"bad\": \"x\"}}",
            key('a'),
            key('b')
        );
        let hub_body = format!("{{\"88\": \"{}\", \"89\": \"{}\"}}", key('a'), key('c'));
        let calls = RefCell::new(Vec::new());
        let fake = |url: &str, timeout: u64| -> Result<(u16, Vec<u8>), String> {
            calls.borrow_mut().push((url.to_string(), timeout));
            if url == KEYDB_URLS[0] {
                Ok((200, keydb_body.as_bytes().to_vec()))
            } else if url == MANIFESTHUB_URL {
                Ok((200, hub_body.as_bytes().to_vec()))
            } else {
                Err("unexpected url".to_string())
            }
        };
        let mut input = base_input();
        input.use_keydb = true;
        input.use_manifesthub = true;
        input.wanted = vec![88, 89];
        let outcome = resolve(&input, Some(&fake));
        set_test_paths(None, None);

        let seen = calls.borrow();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].0, KEYDB_URLS[0]);
        assert_eq!(seen[0].1, 180);
        assert_eq!(seen[1].0, MANIFESTHUB_URL);
        assert_eq!(seen[1].1, 180);
        assert!(keydb.is_file(), "fetched keydb is cached");
        assert!(hub.is_file(), "fetched manifesthub is cached");
        assert_eq!(
            outcome.states.get(&88).map(String::as_str),
            Some("corroborated")
        );
        assert_eq!(outcome.states.get(&89).map(String::as_str), Some("suspect"));
        assert_eq!(
            outcome.keys.get(&89).map(String::as_str),
            Some(key('b').as_str())
        );
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.contains("disagrees with the community pool for 89"))
        );
    }

    #[test]
    fn keydb_falls_back_to_second_url_and_reports_parse_errors() {
        let dir = TempDir::new("fallback");
        let keydb = dir.0.join("missing-keydb.json");
        set_test_paths(Some(keydb), Some(dir.0.join("missing-hub.json")));
        let calls = RefCell::new(Vec::new());
        let fake = |url: &str, _timeout: u64| -> Result<(u16, Vec<u8>), String> {
            calls.borrow_mut().push(url.to_string());
            if url == KEYDB_URLS[0] {
                Ok((200, b"not json".to_vec()))
            } else {
                Ok((200, format!("{{\"90\": \"{}\"}}", key('e')).into_bytes()))
            }
        };
        let mut input = base_input();
        input.use_keydb = true;
        input.wanted = vec![90, 91];
        let outcome = resolve(&input, Some(&fake));
        assert_eq!(calls.borrow().as_slice(), &[KEYDB_URLS[0], KEYDB_URLS[1]]);
        assert_eq!(
            outcome.keys.get(&90).map(String::as_str),
            Some(key('e').as_str())
        );
        assert_eq!(outcome.missing, vec![91]);
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.starts_with("key database: ") && w.contains("not JSON"))
        );
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.starts_with("depot 90: the only candidate"))
        );

        let outcome = keydb_load(false, Some(&fake));
        set_test_paths(None, None);
        assert_eq!(
            outcome.0.get(&90).map(String::as_str),
            Some(key('e').as_str())
        );
        assert!(outcome.1.ends_with("(1 entries)"));
    }

    #[test]
    fn network_failures_degrade_to_notes() {
        let dir = TempDir::new("down");
        set_test_paths(
            Some(dir.0.join("no-keydb.json")),
            Some(dir.0.join("no-hub.json")),
        );
        let fake = |_url: &str, _timeout: u64| -> Result<(u16, Vec<u8>), String> {
            Err("connection refused".to_string())
        };
        let mut input = base_input();
        input.use_keydb = true;
        input.wanted = vec![1];
        let outcome = resolve(&input, Some(&fake));
        assert!(outcome.keys.is_empty());
        assert_eq!(outcome.missing, vec![1]);
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w == &format!("key database: {} -> connection refused", KEYDB_URLS[0]))
        );
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w == &format!("key database: {} -> connection refused", KEYDB_URLS[1]))
        );

        let (keys, note) = manifesthub_load(false, Some(&fake));
        assert!(keys.is_empty());
        assert_eq!(
            note,
            format!("could not fetch {MANIFESTHUB_URL}: connection refused")
        );
        let (_, note) = keydb_load(false, Some(&fake));
        assert_eq!(note, "no key database could be fetched");
        set_test_paths(None, None);
    }
}
