//! Package staging for the three providers in `provider.py`: Ryuu, Hubcap and
//! a local directory.
//!
//! The port keeps the same URLs, headers, status handling and note text as the
//! Python original. Tests pass a fake `http` callback so no test opens a socket.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use regex::Regex;
use serde_json::Value;

pub const USER_AGENT: &str = "zaku/1 (+https://localhost)";
pub const RYUU_BASE: &str = "https://generator.ryuu.lol";
pub const HUBCAP_BASE: &str = "https://hubcapmanifest.com/api/v1";
pub const TIMEOUT: u64 = 60;
pub const HUBCAP_TIMEOUT: u64 = 120;
pub const FILE_TYPE_ZIP: &str = "";
pub const FILE_TYPE_LUA: &str = "lua";
pub const FILE_TYPE_MANIFEST: &str = "manifest";

const METADATA_MAGIC: u32 = 0x1F48_12BE;
const EOF_MAGIC: u32 = 0x32C4_15AB;
const MAX_MANIFEST_BYTES: usize = 64 << 20;
const MAX_VARINT_BYTES: usize = 10;
const STORE_URL: &str = "https://store.steampowered.com/api/appdetails";
const STORE_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0 Safari/537.36";
const STORE_TIMEOUT: u64 = 20;

/// The transport seam: one GET, `(status, body)`, or an error for an unreachable host.
pub type HttpFn<'a> = dyn Fn(&str, &[(String, String)]) -> Result<(u16, Vec<u8>), String> + 'a;

/// Port of `Package` (`provider.py:86`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Package {
    pub appid: i64,
    pub name: String,
    pub source: String,
    pub lua: Option<PathBuf>,
    pub manifests: BTreeMap<i64, PathBuf>,
    pub keys_file: Option<PathBuf>,
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
    pub workdir: Option<PathBuf>,
}

impl Package {
    /// Port of `Package.release` (`provider.py:123`): remove the directory this
    /// package was unpacked into, only when we made one. Idempotent.
    pub fn release(&mut self) {
        if let Some(dir) = self.workdir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// Port of `Package.depot_manifests` (`provider.py:145`): depot id ->
    /// manifest id from the sidecar headers, where the header agrees with the name.
    pub fn depot_manifests(&mut self) -> BTreeMap<i64, i64> {
        let mut out = BTreeMap::new();
        let entries: Vec<(i64, PathBuf)> = self
            .manifests
            .iter()
            .map(|(depot, path)| (*depot, path.clone()))
            .collect();
        for (depot, path) in entries {
            let name = file_name_text(&path);
            let Some((info_depot, info_manifest)) = read_manifest_header(&path) else {
                self.notes.push(format!(
                    "{name} does not parse; it cannot be checked against its name"
                ));
                continue;
            };
            if info_depot != i128::from(depot) || info_manifest <= 0 {
                self.notes.push(format!(
                    "{name} claims depot {info_depot} manifest {info_manifest}; not using it"
                ));
                continue;
            }
            if let Ok(manifest_id) = i64::try_from(info_manifest) {
                out.insert(depot, manifest_id);
            }
        }
        out
    }
}

/// Port of `_collect` (`provider.py:254`): build a `Package` from a directory.
/// `workdir` is deliberately left unset; the providers that make the directory set it.
pub fn collect(root: &Path, prefer: Option<&Path>) -> Result<Package, String> {
    let mut package = Package {
        source: path_text(root),
        ..Package::default()
    };

    let found = sorted_glob(root, ".lua");
    package.lua = match prefer {
        Some(path) => Some(path.to_path_buf()),
        None => found.first().cloned(),
    };
    let others: Vec<PathBuf> = found
        .iter()
        .filter(|path| package.lua.as_ref() != Some(*path))
        .cloned()
        .collect();
    if !others.is_empty() {
        let names = others
            .iter()
            .map(|path| file_name_text(path))
            .collect::<Vec<_>>()
            .join(", ");
        let used = package
            .lua
            .as_ref()
            .map(|path| file_name_text(path))
            .unwrap_or_default();
        package.warnings.push(format!(
            "{} more lua in {} ({names}); used {used}",
            others.len(),
            path_text(root)
        ));
    }

    for path in sorted_glob(root, ".manifest") {
        let name = file_name_text(&path);
        let (depot, manifest_id) = match manifest_name_parts(&name) {
            Some(pair) => pair,
            None => {
                package
                    .notes
                    .push(format!("{name} is not named <depot>_<manifest>.manifest"));
                continue;
            }
        };
        package.manifests.insert(depot, path);
        package
            .notes
            .push(format!("sidecar {depot}_{manifest_id} ({manifest_id})"));
    }

    for name in ["key.vdf", "keys.vdf", "depotkeys.txt", "depotkeys.vdf"] {
        let candidate = root.join(name);
        if candidate.is_file() {
            package.keys_file = Some(candidate);
            break;
        }
    }

    if let Some(lua) = &package.lua
        && let Some(stem) = lua.file_stem().and_then(|stem| stem.to_str())
        && !stem.is_empty()
        && stem.bytes().all(|byte| byte.is_ascii_digit())
        && let Ok(appid) = stem.parse::<i64>()
    {
        package.appid = appid;
    }

    Ok(package)
}

/// Port of `_unpack_zip` (`provider.py:311`): extract a provider zip into `root`,
/// refusing traversal and links before anything is written. Returns the lua and `root`.
pub fn unpack_zip(body: &[u8], root: &Path) -> Result<Option<(PathBuf, PathBuf)>, String> {
    std::fs::create_dir_all(root).map_err(|error| format!("OSError: {error}"))?;
    let mut archive = match zip::ZipArchive::new(Cursor::new(body)) {
        Ok(archive) => archive,
        Err(_) => return Ok(None),
    };
    let len = archive.len();
    for index in 0..len {
        let member = match archive.by_index(index) {
            Ok(member) => member,
            Err(_) => return Ok(None),
        };
        let raw_name = match member.name() {
            Ok(name) => name.into_owned(),
            Err(_) => return Ok(None),
        };
        let name = raw_name.replace('\\', "/");
        if name.starts_with('/')
            || name.starts_with("../")
            || name.contains("/../")
            || name.split('/').any(|part| part == "..")
        {
            return Ok(None);
        }
        // 0xA000 is S_IFLNK; the high 16 bits are the unix mode.
        let mode = member.external_attributes() >> 16;
        if mode != 0 && (mode & 0xF000) == 0xA000 {
            return Ok(None);
        }
    }
    if archive.extract(root).is_err() {
        return Ok(None);
    }
    let luas = sorted_glob(root, ".lua");
    match luas.first() {
        Some(lua) => Ok(Some((lua.clone(), root.to_path_buf()))),
        None => Ok(None),
    }
}

/// Port of `_discard` (`provider.py:354`).
fn discard(root: &Path) {
    let _ = std::fs::remove_dir_all(root);
}

fn looks_like_html(body: &[u8]) -> bool {
    let head: Vec<u8> = body
        .iter()
        .take(256)
        .skip_while(|byte| matches!(**byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
        .map(|byte| byte.to_ascii_lowercase())
        .collect();
    head.starts_with(b"<!doctype") || head.starts_with(b"<html")
}

fn request(
    url: &str,
    headers: &[(String, String)],
    timeout: u64,
    http: Option<&HttpFn<'_>>,
) -> Result<(u16, Vec<u8>), String> {
    if let Some(http) = http {
        return http(url, headers);
    }
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(timeout)));
    let agent: ureq::Agent = config.build().into();
    let mut builder = ureq::http::Request::builder()
        .method(ureq::http::Method::GET)
        .uri(url);
    for (name, value) in headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let built = builder
        .body(Vec::new())
        .map_err(|error| error.to_string())?;
    let mut response = agent.run(built).map_err(|error| error.to_string())?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_vec()
        .map_err(|error| error.to_string())?;
    Ok((status, body))
}

fn unavailable(url: &str, reason: &str) -> String {
    format!("provider.ProviderUnavailable: {url} -> {reason}")
}

fn log_warn(message: &str) {
    eprintln!("  !! {message}");
}

/// Python `_snippet`: the first 160 characters of an error body, one line.
fn http_snippet(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    let cut: String = trimmed.chars().take(160).collect();
    cut.replace('\n', " ")
}

/// Port of `Ryuu` (`provider.py:366`): `X-Auth-Key`, lua or zip, optional branch.
#[derive(Clone, Debug, Default)]
pub struct Ryuu {
    pub key: String,
}

impl Ryuu {
    /// Port of `Ryuu.__init__`: explicit key, else `fixauth.ryuu_key()`, trimmed.
    pub fn new(key: &str) -> Self {
        let base = if key.is_empty() {
            crate::port::ryuu_key()
        } else {
            key.to_string()
        };
        Self {
            key: base.trim().to_string(),
        }
    }

    pub fn configured(&self) -> bool {
        !self.key.is_empty()
    }

    fn headers(&self) -> Vec<(String, String)> {
        vec![
            ("User-Agent".to_string(), USER_AGENT.to_string()),
            ("X-Auth-Key".to_string(), self.key.clone()),
        ]
    }

    /// Port of `Ryuu.fetch` (`provider.py:400`).
    pub fn fetch(
        &self,
        appid: i64,
        branch: &str,
        file_type: &str,
        http: Option<&HttpFn<'_>>,
    ) -> Result<Option<Package>, String> {
        if self.key.is_empty() {
            return Ok(None);
        }
        let mut url = format!("{RYUU_BASE}/api/download/{appid}");
        let mut query: Vec<String> = Vec::new();
        if !file_type.is_empty() {
            query.push(format!("file_type={file_type}"));
        }
        if !branch.is_empty() && branch != "public" {
            query.push(format!("branch={branch}"));
        }
        if !query.is_empty() {
            url.push('?');
            url.push_str(&query.join("&"));
        }

        let (status, body) = match request(&url, &self.headers(), TIMEOUT, http) {
            Ok(pair) => pair,
            Err(reason) => {
                log_warn(&format!("{url} -> {reason}"));
                return Err(unavailable(&url, &reason));
            }
        };
        if status != 200 {
            log_warn(&format!("{url} -> HTTP {status} {}", http_snippet(&body)));
            return Ok(None);
        }

        let root = mkdtemp("zaku-ryuu-")?;
        if body.starts_with(b"PK") {
            if unpack_zip(&body, &root)?.is_none() {
                discard(&root);
                return Ok(None);
            }
        } else {
            let text = String::from_utf8_lossy(&body).into_owned();
            if !text.contains("addappid") {
                discard(&root);
                return Ok(None);
            }
            let lua_path = root.join(format!("{appid}.lua"));
            if let Err(error) = std::fs::write(&lua_path, text.as_bytes()) {
                discard(&root);
                return Err(format!("OSError: {error}"));
            }
        }

        let mut package = collect(&root, None)?;
        package.workdir = Some(root);
        package.appid = appid;
        package.source = "ryuu".to_string();
        package.name = store_name(appid, http);
        Ok(Some(package))
    }

    pub fn quota(&self) -> &'static str {
        ""
    }
}

/// Port of `Hubcap` (`provider.py:455`): `Bearer smm_...`, one zip per app.
#[derive(Clone, Debug, Default)]
pub struct Hubcap {
    pub key: String,
}

impl Hubcap {
    /// Port of `Hubcap.__init__`: explicit key, else `fixauth.hubcap_key()`, trimmed.
    pub fn new(key: &str) -> Self {
        let base = if key.is_empty() {
            crate::port::hubcap_key()
        } else {
            key.to_string()
        };
        Self {
            key: base.trim().to_string(),
        }
    }

    pub fn configured(&self) -> bool {
        !self.key.is_empty()
    }

    fn headers(&self) -> Vec<(String, String)> {
        vec![
            ("User-Agent".to_string(), USER_AGENT.to_string()),
            ("Authorization".to_string(), format!("Bearer {}", self.key)),
        ]
    }

    /// Port of `Hubcap.fetch` (`provider.py:538`).
    pub fn fetch(&self, appid: i64, http: Option<&HttpFn<'_>>) -> Result<Option<Package>, String> {
        if self.key.is_empty() {
            return Ok(None);
        }
        let url = format!("{HUBCAP_BASE}/manifest/{appid}");
        let (status, body) = match request(&url, &self.headers(), HUBCAP_TIMEOUT, http) {
            Ok(pair) => pair,
            Err(reason) => {
                log_warn(&format!("{url} -> {reason}"));
                return Err(unavailable(&url, &reason));
            }
        };
        if status != 200 {
            log_warn(&format!("{url} -> HTTP {status} {}", http_snippet(&body)));
            return Ok(None);
        }
        if looks_like_html(&body) {
            return Ok(None);
        }

        let root = mkdtemp("zaku-hubcap-")?;
        if unpack_zip(&body, &root)?.is_none() {
            discard(&root);
            return Ok(None);
        }

        let mut package = collect(&root, None)?;
        package.workdir = Some(root);
        package.appid = appid;
        package.source = "hubcap".to_string();
        package.name = store_name(appid, http);
        Ok(Some(package))
    }

    /// Port of `Hubcap.quota` (`provider.py:517`): today's allowance, or `""`.
    pub fn quota(&self) -> String {
        if self.key.is_empty() {
            return String::new();
        }
        let url = format!("{HUBCAP_BASE}/user/stats");
        let Ok((status, body)) = request(&url, &self.headers(), 30, None) else {
            return String::new();
        };
        if status != 200 || looks_like_html(&body) {
            return String::new();
        }
        let Ok(data) = serde_json::from_slice::<serde_json::Value>(&body) else {
            return String::new();
        };
        let Some(obj) = data.as_object() else {
            return String::new();
        };
        let used = obj.get("daily_usage");
        let limit = obj.get("daily_limit");
        if used.is_none() && limit.is_none() {
            return String::new();
        }
        let show = |value: Option<&serde_json::Value>| match value {
            Some(serde_json::Value::Number(number)) => number.to_string(),
            Some(serde_json::Value::String(text)) => text.clone(),
            _ => "?".to_string(),
        };
        format!("hubcap daily: {}/{}", show(used), show(limit))
    }
}

/// Port of `Local` (`provider.py:571`): a directory the operator already has.
#[derive(Clone, Debug, Default)]
pub struct Local {
    pub root: String,
}

impl Local {
    pub fn new(root: &str) -> Self {
        Self {
            root: root.to_string(),
        }
    }

    pub fn configured(&self) -> bool {
        !self.root.is_empty()
    }

    pub fn quota(&self) -> &'static str {
        ""
    }

    /// Port of `Local.fetch` (`provider.py:591`).
    pub fn fetch(&self, appid: i64, http: Option<&HttpFn<'_>>) -> Result<Option<Package>, String> {
        let spec = if self.root.is_empty() {
            appid.to_string()
        } else {
            self.root.clone()
        };
        let source = expanduser(&spec);
        if !source.exists() {
            return Ok(None);
        }

        let mut package;
        if source.is_file() && is_zip_file(&source) {
            let root = mkdtemp("zaku-local-")?;
            if !extract_local_zip(&source, &root) {
                discard(&root);
                return Ok(None);
            }
            package = collect(&root, None)?;
            // The archive is the operator's; the directory it was unpacked into is
            // ours. Only the second is ever removed.
            package.workdir = Some(root);
        } else if source.is_dir() {
            package = collect(&source, None)?;
        } else if source
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lua"))
        {
            let parent = parent_or_dot(&source);
            package = collect(&parent, Some(&source))?;
        } else if manifest_name_parts(&file_name_text(&source)).is_some() {
            let parent = parent_or_dot(&source);
            package = collect(&parent, None)?;
            let Some((depot, _)) = manifest_name_parts(&file_name_text(&source)) else {
                return Ok(None);
            };
            package.manifests.insert(depot, source.clone());
        } else {
            return Ok(None);
        }

        if package.appid == 0 {
            package.appid = appid;
        }
        package.source = "local".to_string();
        if package.name.is_empty() {
            package.name = store_name(package.appid, http);
        }
        Ok(Some(package))
    }
}

/// Port of `_store_name` (`provider.py:649`): the store's name for an app id, or
/// `""`. A caller-supplied `http` replaces the network, so tests never reach the store.
fn store_name(appid: i64, http: Option<&HttpFn<'_>>) -> String {
    if http.is_some() {
        return String::new();
    }
    let url = format!("{STORE_URL}?appids={appid}&filters=basic,price_overview");
    let headers = vec![
        ("User-Agent".to_string(), STORE_USER_AGENT.to_string()),
        (
            "Accept".to_string(),
            "application/json,text/html".to_string(),
        ),
    ];
    let Ok((status, body)) = request(&url, &headers, STORE_TIMEOUT, None) else {
        return String::new();
    };
    if !(200..300).contains(&status) {
        return String::new();
    }
    store_name_from_body(&body, appid)
}

/// The name out of an `appdetails` body: the requested key's `success` entry, else
/// the first successful entry, matching `steamapi._entry_for` + `store_app_from`.
fn store_name_from_body(body: &[u8], appid: i64) -> String {
    let text = String::from_utf8_lossy(body);
    let Ok(Value::Object(data)) = serde_json::from_str::<Value>(&text) else {
        return String::new();
    };
    let successful = |value: &Value| {
        value
            .as_object()
            .is_some_and(|object| truthy(object.get("success")))
    };
    let entry = data
        .get(&appid.to_string())
        .filter(|value| successful(value))
        .or_else(|| data.values().find(|value| successful(value)));
    let Some(entry) = entry else {
        return String::new();
    };
    let Some(info) = entry.get("data").and_then(Value::as_object) else {
        return String::new();
    };
    info.get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

/// Port of `provider.get(spec)` dispatch: a provider by name, or the first
/// configured one (`ryuu`, then `hubcap`, then `local`), then fetch a package.
pub fn fetch(
    spec: &str,
    appid: i64,
    branch: &str,
    http: Option<&HttpFn<'_>>,
) -> Result<Option<Package>, String> {
    let spec_arg = if spec.is_empty() {
        None
    } else {
        Some(spec.to_string())
    };
    match crate::port::get(spec_arg)? {
        crate::port::ProviderInstance::Ryuu { key } => {
            Ryuu { key }.fetch(appid, branch, FILE_TYPE_ZIP, http)
        }
        crate::port::ProviderInstance::Hubcap { key } => Hubcap { key }.fetch(appid, http),
        crate::port::ProviderInstance::Local => Local::default().fetch(appid, http),
    }
}

fn is_zip_file(path: &Path) -> bool {
    std::fs::File::open(path)
        .ok()
        .and_then(|file| zip::ZipArchive::new(file).ok())
        .is_some()
}

fn extract_local_zip(source: &Path, root: &Path) -> bool {
    let Ok(file) = std::fs::File::open(source) else {
        return false;
    };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return false;
    };
    let len = archive.len();
    for index in 0..len {
        let Ok(member) = archive.by_index(index) else {
            return false;
        };
        let Ok(raw_name) = member.name() else {
            return false;
        };
        let name = raw_name.replace('\\', "/");
        if name.starts_with('/')
            || name.contains("/../")
            || name.split('/').any(|part| part == "..")
        {
            return false;
        }
    }
    archive.extract(root).is_ok()
}

fn sorted_glob(root: &Path, suffix: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let matched = if cfg!(windows) {
                name.to_lowercase().ends_with(suffix)
            } else {
                name.ends_with(suffix)
            };
            if matched {
                out.push(entry.path());
            }
        }
    }
    out.sort_by(|left, right| {
        let left = left.to_string_lossy();
        let right = right.to_string_lossy();
        if cfg!(windows) {
            left.to_lowercase().cmp(&right.to_lowercase())
        } else {
            left.cmp(&right)
        }
    });
    out
}

/// `luatools.from_manifest_name`: `(depot, manifest)` from `<depot>_<manifest>.manifest`.
fn manifest_name_parts(name: &str) -> Option<(i64, i64)> {
    let pattern = Regex::new(r"(?i)(?P<depot>\d+)_(?P<manifest>\d+)\.manifest\s*$").ok()?;
    let normalized = name.replace('\\', "/");
    let basename = normalized.rsplit('/').next().unwrap_or(&normalized);
    let captures = pattern.captures(basename)?;
    let depot = captures
        .name("depot")
        .and_then(|m| m.as_str().parse::<i64>().ok())
        .unwrap_or(0);
    let manifest = captures
        .name("manifest")
        .and_then(|m| m.as_str().parse::<i64>().ok())
        .unwrap_or(0);
    Some((depot, manifest))
}

/// `manifest.read`: the header's `(depot_id, manifest_id)`, or `None` when the
/// file is missing, truncated, unreadable or not a manifest.
fn read_manifest_header(path: &Path) -> Option<(i128, i128)> {
    if !path.is_file() {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let raw = if data.len() > MAX_MANIFEST_BYTES {
        &data[..MAX_MANIFEST_BYTES]
    } else {
        &data[..]
    };
    if raw.len() < 8 {
        return None;
    }
    let zipped = &raw[..2] == b"PK";
    let bytes = if zipped {
        unwrap_manifest_zip(raw)?
    } else {
        raw.to_vec()
    };
    if bytes.len() < 8 {
        return None;
    }
    parse_manifest_first(&bytes)
}

fn unwrap_manifest_zip(raw: &[u8]) -> Option<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(raw)).ok()?;
    let len = archive.len();
    let mut names: Vec<String> = Vec::new();
    for index in 0..len {
        let member = archive.by_index(index).ok()?;
        let name = member.name().ok()?.into_owned();
        if !name.ends_with('/') {
            names.push(name);
        }
    }
    if names.is_empty() {
        return None;
    }
    names.sort_by(|left, right| {
        let left_key = (!left.to_lowercase().ends_with(".manifest"), left.clone());
        let right_key = (!right.to_lowercase().ends_with(".manifest"), right.clone());
        left_key.cmp(&right_key)
    });
    let wanted = &names[0];
    let mut member = archive.by_name(wanted).ok()?;
    let mut out = Vec::new();
    member.read_to_end(&mut out).ok()?;
    Some(out)
}

fn read_varint(data: &[u8], mut at: usize) -> Option<(i128, usize)> {
    let mut value: i128 = 0;
    let mut shift: u32 = 0;
    for _ in 0..MAX_VARINT_BYTES {
        let byte = *data.get(at)?;
        at += 1;
        value |= i128::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Some((value, at));
        }
        shift += 7;
    }
    None
}

fn skip_field(data: &[u8], at: usize, wire: i128) -> Option<usize> {
    match wire {
        0 => Some(read_varint(data, at)?.1),
        1 => at.checked_add(8),
        5 => at.checked_add(4),
        2 => {
            let (length, next) = read_varint(data, at)?;
            let length = usize::try_from(length).ok()?;
            next.checked_add(length)
        }
        _ => None,
    }
}

fn parse_manifest_metadata(meta: &[u8]) -> Option<(i128, i128)> {
    let mut depot_id: i128 = 0;
    let mut manifest_id: i128 = 0;
    let mut at = 0usize;
    while at < meta.len() {
        let (tag, next) = read_varint(meta, at)?;
        at = next;
        if tag < 0 {
            return None;
        }
        let field = tag >> 3;
        let wire = tag & 0x07;
        if wire == 0 {
            let (value, next) = read_varint(meta, at)?;
            at = next;
            if value < 0 {
                return None;
            }
            if field == 1 {
                depot_id = value;
            } else if field == 2 {
                manifest_id = value;
            }
        } else {
            at = skip_field(meta, at, wire)?;
        }
    }
    Some((depot_id, manifest_id))
}

fn parse_manifest_first(data: &[u8]) -> Option<(i128, i128)> {
    let mut at = 0usize;
    while at + 8 <= data.len() {
        let magic = u32::from_le_bytes(data[at..at + 4].try_into().ok()?);
        let length = u32::from_le_bytes(data[at + 4..at + 8].try_into().ok()?) as usize;
        at += 8;
        if magic == EOF_MAGIC {
            return None;
        }
        if length > data.len() - at {
            return None;
        }
        let payload = &data[at..at + length];
        at += length;
        if magic == METADATA_MAGIC {
            return parse_manifest_metadata(payload);
        }
    }
    None
}

fn file_name_text(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn path_text(path: &Path) -> String {
    let raw = path.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        raw.replace('/', "\\")
    }
    #[cfg(not(windows))]
    {
        raw
    }
}

fn parent_or_dot(path: &Path) -> PathBuf {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let path = PathBuf::from(profile);
            if !path.as_os_str().is_empty() {
                return Some(path);
            }
        }
        let drive = std::env::var_os("HOMEDRIVE")?;
        let rest = std::env::var_os("HOMEPATH")?;
        let mut joined = drive.to_string_lossy().into_owned();
        joined.push_str(&rest.to_string_lossy());
        Some(PathBuf::from(joined))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

fn expanduser(spec: &str) -> PathBuf {
    if spec == "~"
        && let Some(home) = home_dir()
    {
        return home;
    }
    if let Some(rest) = spec.strip_prefix("~/").or_else(|| spec.strip_prefix("~\\"))
        && let Some(home) = home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(spec)
}

fn mkdtemp(prefix: &str) -> Result<PathBuf, String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let base = std::env::temp_dir();
    for _ in 0..100 {
        let count = COUNTER.fetch_add(1, Ordering::Relaxed);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let name = format!("{prefix}{}-{stamp:x}-{count:x}", std::process::id());
        let dir = base.join(name);
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("OSError: {error}")),
        }
    }
    Err("OSError: could not create a temporary directory".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::Write as _;

    type Seen = RefCell<Vec<(String, Vec<(String, String)>)>>;
    use zip::write::SimpleFileOptions;

    fn temp_root(tag: &str) -> PathBuf {
        mkdtemp(&format!("zaku-provider-test-{tag}-")).expect("temp dir")
    }

    fn no_network(_url: &str, _headers: &[(String, String)]) -> Result<(u16, Vec<u8>), String> {
        panic!("a local fetch must not touch the network")
    }

    fn manifest_bytes(depot: u64, manifest: u64) -> Vec<u8> {
        fn put_varint(out: &mut Vec<u8>, mut value: u64) {
            loop {
                let mut byte = (value & 0x7f) as u8;
                value >>= 7;
                if value != 0 {
                    byte |= 0x80;
                }
                out.push(byte);
                if value == 0 {
                    break;
                }
            }
        }
        let mut payload = Vec::new();
        payload.push(0x08);
        put_varint(&mut payload, depot);
        payload.push(0x10);
        put_varint(&mut payload, manifest);
        let mut out = Vec::new();
        out.extend_from_slice(&0x1F48_12BEu32.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&payload);
        out.extend_from_slice(&0x32C4_15ABu32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out
    }

    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .expect("start file");
            writer.write_all(data).expect("write entry");
        }
        writer.finish().expect("finish zip").into_inner()
    }

    fn build_symlink_zip(name: &str, target: &str) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .add_symlink(name, target, SimpleFileOptions::default())
            .expect("add symlink");
        writer.finish().expect("finish zip").into_inner()
    }

    #[test]
    fn collect_inventories_lua_manifests_and_keys() {
        let root = temp_root("collect");
        std::fs::write(root.join("a.lua"), b"addappid(1)").unwrap();
        std::fs::write(root.join("b.lua"), b"addappid(2)").unwrap();
        std::fs::write(root.join("100_200.manifest"), manifest_bytes(100, 200)).unwrap();
        std::fs::write(root.join("300_400.manifest"), manifest_bytes(1, 2)).unwrap();
        std::fs::write(root.join("500_600.manifest"), b"not a manifest").unwrap();
        std::fs::write(root.join("999.manifest"), b"x").unwrap();
        std::fs::write(root.join("bad.manifest"), b"x").unwrap();
        std::fs::write(root.join("key.vdf"), b"100;deadbeef\n").unwrap();
        std::fs::write(root.join("keys.vdf"), b"100;deadbeef\n").unwrap();

        let mut package = collect(&root, None).unwrap();
        assert_eq!(package.source, path_text(&root));
        assert_eq!(package.lua, Some(root.join("a.lua")));
        assert_eq!(
            package.warnings,
            vec![format!(
                "1 more lua in {} (b.lua); used a.lua",
                path_text(&root)
            )]
        );
        assert_eq!(package.manifests.len(), 3);
        assert_eq!(
            package.manifests.get(&100),
            Some(&root.join("100_200.manifest"))
        );
        assert_eq!(
            package.manifests.get(&300),
            Some(&root.join("300_400.manifest"))
        );
        assert_eq!(
            package.manifests.get(&500),
            Some(&root.join("500_600.manifest"))
        );
        assert_eq!(package.keys_file, Some(root.join("key.vdf")));
        assert_eq!(package.appid, 0);
        assert_eq!(
            package.notes,
            vec![
                "sidecar 100_200 (200)".to_string(),
                "sidecar 300_400 (400)".to_string(),
                "sidecar 500_600 (600)".to_string(),
                "999.manifest is not named <depot>_<manifest>.manifest".to_string(),
                "bad.manifest is not named <depot>_<manifest>.manifest".to_string(),
            ]
        );

        let depots = package.depot_manifests();
        assert_eq!(depots, BTreeMap::from([(100, 200)]));
        assert!(
            package
                .notes
                .contains(&"300_400.manifest claims depot 1 manifest 2; not using it".to_string())
        );
        assert!(package.notes.contains(
            &"500_600.manifest does not parse; it cannot be checked against its name".to_string()
        ));
        assert!(package.workdir.is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn collect_prefers_the_named_lua_and_reads_the_appid_from_its_stem() {
        let root = temp_root("prefer");
        std::fs::write(root.join("a.lua"), b"").unwrap();
        std::fs::write(root.join("b.lua"), b"").unwrap();
        let package = collect(&root, Some(&root.join("b.lua"))).unwrap();
        assert_eq!(package.lua, Some(root.join("b.lua")));
        assert_eq!(
            package.warnings,
            vec![format!(
                "1 more lua in {} (a.lua); used b.lua",
                path_text(&root)
            )]
        );
        std::fs::remove_dir_all(&root).unwrap();

        let numeric = temp_root("stem");
        std::fs::write(numeric.join("658620.lua"), b"").unwrap();
        let package = collect(&numeric, None).unwrap();
        assert_eq!(package.appid, 658620);
        assert!(package.warnings.is_empty());
        std::fs::remove_dir_all(&numeric).unwrap();
    }

    #[test]
    fn unpack_zip_accepts_a_plain_lua_zip_and_refuses_escapes_and_links() {
        let root = temp_root("unpack");
        let good = build_zip(&[
            ("123.lua", b"addappid(123)"),
            ("100_200.manifest", &manifest_bytes(100, 200)),
        ]);
        let got = unpack_zip(&good, &root).unwrap().expect("unpacked");
        assert_eq!(got.0, root.join("123.lua"));
        assert_eq!(got.1, root);
        assert!(root.join("100_200.manifest").is_file());
        std::fs::remove_dir_all(&root).unwrap();

        let bad_root = temp_root("unpack-bad");
        assert!(unpack_zip(b"not a zip", &bad_root).unwrap().is_none());
        assert!(
            unpack_zip(&build_zip(&[("readme.txt", b"x")]), &bad_root)
                .unwrap()
                .is_none()
        );
        assert!(
            unpack_zip(&build_zip(&[("../evil.lua", b"x")]), &bad_root)
                .unwrap()
                .is_none()
        );
        assert!(
            unpack_zip(&build_zip(&[("/abs.lua", b"x")]), &bad_root)
                .unwrap()
                .is_none()
        );
        assert!(
            unpack_zip(&build_zip(&[("a/../../evil.lua", b"x")]), &bad_root)
                .unwrap()
                .is_none()
        );
        assert!(
            unpack_zip(&build_symlink_zip("link.lua", "target.lua"), &bad_root)
                .unwrap()
                .is_none()
        );
        assert!(!bad_root.join("evil.lua").exists());
        std::fs::remove_dir_all(&bad_root).unwrap();
    }

    #[test]
    fn ryuu_fetch_builds_urls_headers_and_uses_a_bare_lua_body() {
        let seen: Seen = RefCell::new(Vec::new());
        let http = |url: &str, headers: &[(String, String)]| {
            seen.borrow_mut().push((url.to_string(), headers.to_vec()));
            Ok((200, b"addappid(12345)\naddtoken(12345,\"x\")\n".to_vec()))
        };
        let ryuu = Ryuu {
            key: "k".to_string(),
        };
        let mut package = ryuu
            .fetch(12345, "", FILE_TYPE_ZIP, Some(&http))
            .unwrap()
            .expect("package");
        assert_eq!(package.source, "ryuu");
        assert_eq!(package.appid, 12345);
        assert_eq!(
            package.lua,
            Some(package.workdir.clone().unwrap().join("12345.lua"))
        );
        assert!(package.workdir.is_some());
        let lua = package.lua.clone().unwrap();
        assert_eq!(
            std::fs::read_to_string(&lua).unwrap(),
            "addappid(12345)\naddtoken(12345,\"x\")\n"
        );
        {
            let seen = seen.borrow();
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0].0, "https://generator.ryuu.lol/api/download/12345");
            assert_eq!(
                seen[0].1,
                vec![
                    ("User-Agent".to_string(), USER_AGENT.to_string()),
                    ("X-Auth-Key".to_string(), "k".to_string()),
                ]
            );
        }
        let workdir = package.workdir.clone().unwrap();
        package.release();
        assert!(!workdir.exists());
        assert!(package.workdir.is_none());
        package.release();

        seen.borrow_mut().clear();
        let package = ryuu
            .fetch(7, "public", FILE_TYPE_LUA, Some(&http))
            .unwrap()
            .unwrap();
        assert_eq!(
            seen.borrow()[0].0,
            "https://generator.ryuu.lol/api/download/7?file_type=lua"
        );
        if let Some(dir) = &package.workdir {
            std::fs::remove_dir_all(dir).unwrap();
        }

        seen.borrow_mut().clear();
        let package = ryuu
            .fetch(7, "beta", FILE_TYPE_ZIP, Some(&http))
            .unwrap()
            .unwrap();
        assert_eq!(
            seen.borrow()[0].0,
            "https://generator.ryuu.lol/api/download/7?branch=beta"
        );
        if let Some(dir) = &package.workdir {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn ryuu_fetch_unpacks_a_zip_and_reports_non_carried_apps() {
        let body = build_zip(&[
            ("4242.lua", b"addappid(4242)"),
            ("100_200.manifest", &manifest_bytes(100, 200)),
        ]);
        let http = move |_url: &str, _headers: &[(String, String)]| Ok((200, body.clone()));
        let ryuu = Ryuu {
            key: "k".to_string(),
        };
        let mut package = ryuu
            .fetch(4242, "", FILE_TYPE_ZIP, Some(&http))
            .unwrap()
            .unwrap();
        assert_eq!(package.manifests.len(), 1);
        assert_eq!(package.notes, vec!["sidecar 100_200 (200)".to_string()]);
        package.release();

        let missing = |_url: &str, _headers: &[(String, String)]| {
            Ok((404, b"{\"error\":\"Game not found\"}".to_vec()))
        };
        assert!(
            ryuu.fetch(1, "", FILE_TYPE_ZIP, Some(&missing))
                .unwrap()
                .is_none()
        );

        let no_lua = |_url: &str, _headers: &[(String, String)]| Ok((200, b"plain text".to_vec()));
        assert!(
            ryuu.fetch(1, "", FILE_TYPE_ZIP, Some(&no_lua))
                .unwrap()
                .is_none()
        );

        let down =
            |_url: &str, _headers: &[(String, String)]| Err("connection refused".to_string());
        let err = ryuu.fetch(1, "", FILE_TYPE_ZIP, Some(&down)).unwrap_err();
        assert!(err.starts_with("provider.ProviderUnavailable: https://generator.ryuu.lol/api/download/1 -> connection refused"));

        let empty = Ryuu { key: String::new() };
        let panic_http =
            |_url: &str, _headers: &[(String, String)]| -> Result<(u16, Vec<u8>), String> {
                panic!("empty key must not reach the network");
            };
        assert!(
            empty
                .fetch(1, "", FILE_TYPE_ZIP, Some(&panic_http))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn hubcap_fetch_uses_bearer_auth_and_refuses_html() {
        let body = build_zip(&[("555.lua", b"addappid(555)")]);
        let seen: Seen = RefCell::new(Vec::new());
        let http = |url: &str, headers: &[(String, String)]| {
            seen.borrow_mut().push((url.to_string(), headers.to_vec()));
            Ok((200, body.clone()))
        };
        let hubcap = Hubcap {
            key: "smm_key".to_string(),
        };
        let mut package = hubcap.fetch(555, Some(&http)).unwrap().unwrap();
        assert_eq!(package.source, "hubcap");
        assert_eq!(package.appid, 555);
        assert_eq!(
            seen.borrow()[0].0,
            "https://hubcapmanifest.com/api/v1/manifest/555"
        );
        assert_eq!(
            seen.borrow()[0].1,
            vec![
                ("User-Agent".to_string(), USER_AGENT.to_string()),
                ("Authorization".to_string(), "Bearer smm_key".to_string()),
            ]
        );
        package.release();

        let html = |_url: &str, _headers: &[(String, String)]| {
            Ok((200, b"  <!DOCTYPE html><html>cloudflare</html>".to_vec()))
        };
        assert!(hubcap.fetch(1, Some(&html)).unwrap().is_none());

        let denied = |_url: &str, _headers: &[(String, String)]| Ok((403, b"no".to_vec()));
        assert!(hubcap.fetch(1, Some(&denied)).unwrap().is_none());

        let down = |_url: &str, _headers: &[(String, String)]| Err("timed out".to_string());
        let err = hubcap.fetch(1, Some(&down)).unwrap_err();
        assert!(err.contains("provider.ProviderUnavailable"));
        assert!(err.contains("timed out"));
    }

    #[test]
    fn local_fetch_handles_a_directory_a_lua_a_manifest_and_a_zip() {
        let http: &HttpFn<'_> = &no_network;
        let root = temp_root("local-dir");
        std::fs::write(root.join("658620.lua"), b"addappid(658620)").unwrap();
        std::fs::write(root.join("100_200.manifest"), manifest_bytes(100, 200)).unwrap();
        std::fs::write(root.join("key.vdf"), b"100;deadbeef\n").unwrap();

        let mut package = Local::new(&path_text(&root))
            .fetch(1, Some(http))
            .unwrap()
            .unwrap();
        assert_eq!(package.appid, 658620);
        assert_eq!(package.source, "local");
        assert!(package.workdir.is_none());
        assert_eq!(package.manifests.len(), 1);
        assert_eq!(package.depot_manifests(), BTreeMap::from([(100, 200)]));

        std::fs::write(root.join("a.lua"), b"addappid(9)").unwrap();
        let package = Local::new(&path_text(&root.join("a.lua")))
            .fetch(55, Some(http))
            .unwrap()
            .unwrap();
        assert_eq!(package.lua, Some(root.join("a.lua")));
        assert_eq!(package.appid, 55);
        assert_eq!(package.warnings.len(), 1);
        assert!(package.warnings[0].contains("658620.lua"));

        std::fs::remove_dir_all(&root).unwrap();

        let manifest_dir = temp_root("local-manifest");
        let manifest = manifest_dir.join("100_200.manifest");
        std::fs::write(&manifest, manifest_bytes(100, 200)).unwrap();
        let package = Local::new(&path_text(&manifest))
            .fetch(77, Some(http))
            .unwrap()
            .unwrap();
        assert_eq!(package.appid, 77);
        assert_eq!(package.manifests.get(&100), Some(&manifest));
        std::fs::remove_dir_all(&manifest_dir).unwrap();

        let zipped = temp_root("local-zip");
        let zip_path = zipped.join("pkg.zip");
        std::fs::write(
            &zip_path,
            build_zip(&[
                ("658620.lua", b"addappid(658620)"),
                ("100_200.manifest", &manifest_bytes(100, 200)),
            ]),
        )
        .unwrap();
        let mut package = Local::new(&path_text(&zip_path))
            .fetch(1, Some(http))
            .unwrap()
            .unwrap();
        assert_eq!(package.source, "local");
        assert!(package.workdir.is_some());
        let workdir = package.workdir.clone().unwrap();
        assert!(workdir.join("658620.lua").is_file());
        package.release();
        assert!(!workdir.exists());
        std::fs::remove_dir_all(&zipped).unwrap();
    }

    #[test]
    fn local_fetch_returns_none_for_missing_or_unusable_input() {
        let http: &HttpFn<'_> = &no_network;
        let root = temp_root("local-none");
        let missing = root.join("absent");
        assert!(
            Local::new(&path_text(&missing))
                .fetch(1, Some(http))
                .unwrap()
                .is_none()
        );

        let garbage = root.join("thing.bin");
        std::fs::write(&garbage, b"nope").unwrap();
        assert!(
            Local::new(&path_text(&garbage))
                .fetch(1, Some(http))
                .unwrap()
                .is_none()
        );

        let escape = root.join("escape.zip");
        std::fs::write(&escape, build_zip(&[("../evil.lua", b"x")])).unwrap();
        assert!(
            Local::new(&path_text(&escape))
                .fetch(1, Some(http))
                .unwrap()
                .is_none()
        );
        std::fs::remove_dir_all(&root).unwrap();

        assert!(
            Local::default()
                .fetch(9_999_999_999_999, Some(http))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn store_name_reads_the_requested_entry_or_the_first_successful_one() {
        let body = br#"{"620":{"success":true,"data":{"name":"Portal 2","steam_appid":620}}}"#;
        assert_eq!(store_name_from_body(body, 620), "Portal 2");
        let fallback =
            br#"{"999":{"success":false},"620":{"success":true,"data":{"name":"Portal 2"}}}"#;
        assert_eq!(store_name_from_body(fallback, 620), "Portal 2");
        let declined = br#"{"620":{"success":false}}"#;
        assert_eq!(store_name_from_body(declined, 620), "");
        assert_eq!(store_name_from_body(b"not json", 620), "");
    }

    #[test]
    fn manifest_names_parse_like_luatools() {
        assert_eq!(manifest_name_parts("100_200.manifest"), Some((100, 200)));
        assert_eq!(
            manifest_name_parts("dir\\100_200.MANIFEST"),
            Some((100, 200))
        );
        assert_eq!(manifest_name_parts("x_1_2.manifest"), Some((1, 2)));
        assert_eq!(manifest_name_parts("100_200.manifest.bak"), None);
        assert_eq!(manifest_name_parts("999.manifest"), None);
    }

    #[test]
    fn fetch_rejects_an_unknown_provider_and_constructors_trim_keys() {
        let err = fetch("nope", 1, "", None).unwrap_err();
        assert_eq!(
            err,
            "provider.ProviderUnavailable: unknown provider 'nope'; known: local, ryuu, hubcap"
        );
        assert_eq!(Ryuu::new("  k  ").key, "k");
        assert_eq!(Hubcap::new(" smm  ").key, "smm");
        assert!(Local::new("/x").configured());
        assert!(!Local::default().configured());
    }
}
