//! What the request handlers read: the server's token, root and the state on
//! disk that `status()` and the credential routes report.
//!
//! The credential directory, the library file and the default download root
//! are resolved the same way `fixauth.py`, `library.py` and `zakuro_cli.py`
//! resolve them, so a machine with a token or a pasted key sees the same
//! answers from both front ends.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::data::{
    CREDENTIAL_NAMES, CREDENTIALS, EXIT_NEEDS_ATTENTION, fix_sources_json, kinds_json, now_rfc3339,
    py_repr, upload_hosts,
};
use super::jobs::{self, Job, Manager as JobManager};

pub fn home_dir() -> PathBuf {
    if cfg!(windows) {
        if let Some(profile) = std::env::var_os("USERPROFILE")
            && !profile.is_empty()
        {
            return PathBuf::from(profile);
        }
        let drive = std::env::var_os("HOMEDRIVE").unwrap_or_default();
        let path = std::env::var_os("HOMEPATH").unwrap_or_default();
        let mut joined = drive;
        joined.push(path);
        if !joined.is_empty() {
            return PathBuf::from(joined);
        }
        return PathBuf::from(".");
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn env_trimmed(name: &str) -> String {
    std::env::var(name)
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

/// Python `Path(raw).expanduser()` for the `~` forms the routes accept.
pub fn expanduser(raw: &str) -> String {
    if raw == "~" {
        return home_dir().to_string_lossy().into_owned();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return home_dir().join(rest).to_string_lossy().into_owned();
    }
    raw.to_string()
}

pub fn default_root() -> String {
    home_dir()
        .join("zakuro-depots")
        .to_string_lossy()
        .into_owned()
}

/// `zakuro_cli.guard_destination(dest, False)`: `Some(code)` when refused.
/// Refused when the destination or any parent holds a `steamapps` directory.
pub fn guard_destination(dest: &Path, what: &str) -> Option<(&'static str, PathBuf)> {
    let mut candidates: Vec<PathBuf> = vec![dest.to_path_buf()];
    let mut current = dest.to_path_buf();
    while let Some(parent) = current.parent() {
        if parent.as_os_str().is_empty() {
            // Python's relative Path parents include "." as the last entry.
            candidates.push(PathBuf::from("."));
            break;
        }
        candidates.push(parent.to_path_buf());
        current = parent.to_path_buf();
    }
    for candidate in candidates {
        if candidate.join("steamapps").is_dir() {
            let code = if what == "fix" {
                "steam_library_fix"
            } else {
                "steam_library_download"
            };
            return Some((code, candidate));
        }
    }
    None
}

pub struct Server {
    pub token: String,
    pub root: String,
    pub suggested_root: String,
    pub auth_dir: PathBuf,
    pub max_running: u32,
    pub jobs: std::sync::Arc<JobManager>,
}

impl Server {
    pub fn new(token: String, root: Option<String>, max_running: u32) -> Self {
        let root = root.filter(|r| !r.is_empty()).unwrap_or_else(default_root);
        let suggested_root = if guard_destination(Path::new(&root), "download").is_none() {
            root.clone()
        } else {
            default_root()
        };
        Self {
            token,
            root,
            suggested_root,
            auth_dir: PathBuf::new(),
            max_running,
            jobs: JobManager::new(max_running),
        }
    }

    pub fn default_max_running() -> u32 {
        let raw = env_trimmed("ZC_MAX_RUNNING");
        if !raw.is_empty()
            && raw.chars().all(|c| c.is_ascii_digit())
            && let Ok(n) = raw.parse::<u32>()
            && n > 0
        {
            return n;
        }
        2
    }

    fn auth_dir_arg(&self) -> Value {
        if self.auth_dir.as_os_str().is_empty() {
            Value::Null
        } else {
            Value::String(self.auth_dir.to_string_lossy().into_owned())
        }
    }

    pub fn status(&self) -> Value {
        let (running, queued, rate) = self.job_counts();
        let rate = if running == 0 { json!(0) } else { json!(rate) };
        json!({
            "tool": "zaku",
            "root": self.root,
            "suggested_root": self.suggested_root,
            "root_refused": self.suggested_root != self.root,
            "auth": !self.token.is_empty(),
            "os_choices": ["windows", "linux", "macos"],
            "providers": self.providers(),
            "fix_sources": fix_sources_json(),
            "credentials": self.credentials(),
            "upload_hosts": upload_hosts(),
            "kinds": kinds_json(),
            "running": running,
            "queued": queued,
            "max_running": self.max_running,
            "rate": rate,
        })
    }

    fn job_counts(&self) -> (u32, u32, f64) {
        self.jobs.active_counts()
    }

    fn providers(&self) -> Value {
        let ryuu = !self.ryuu_key().is_empty();
        let hubcap = !self.hubcap_key().is_empty();
        json!([
            {"name": "ryuu", "configured": ryuu, "quota": ""},
            {"name": "hubcap", "configured": hubcap, "quota": ""},
            {"name": "local", "configured": false, "quota": ""},
        ])
    }

    pub fn ryuu_key(&self) -> String {
        let env = env_trimmed("ZY_RYUU_KEY");
        if !env.is_empty() {
            return env;
        }
        fixauth_rs::port::load_ryuu_key(self.auth_dir_arg()).unwrap_or_default()
    }

    pub fn hubcap_key(&self) -> String {
        let env = env_trimmed("ZY_HUBCAP_KEY");
        if !env.is_empty() {
            return env;
        }
        fixauth_rs::port::load_hubcap_key(self.auth_dir_arg()).unwrap_or_default()
    }

    pub fn upload_token(&self) -> String {
        let env = env_trimmed("ZAKU_UPLOAD_TOKEN");
        if !env.is_empty() {
            return env;
        }
        fixauth_rs::port::load_upload_token(self.auth_dir_arg()).unwrap_or_default()
    }

    pub fn lua_token(&self) -> String {
        let env = env_trimmed("ZY_FIXES_TOKEN");
        if !env.is_empty() {
            return env;
        }
        let pasted = fixauth_rs::port::load_lua_token(self.auth_dir_arg()).unwrap_or_default();
        if !pasted.is_empty() {
            return pasted;
        }
        self.lua_session_access()
    }

    pub fn ryuu_cookie(&self) -> String {
        let marker = fixauth_rs::port::load(self.auth_dir_arg()).unwrap_or(Value::Null);
        Self::session_attr(&marker, "value")
    }

    pub fn jobs_list(&self) -> Value {
        Value::Array(self.jobs.all())
    }

    pub fn clear_finished(&self) -> usize {
        self.jobs.clear_finished()
    }

    /// Queue one run from the request body: `kind`, `target`, `options`.
    /// Returns the started job's JSON or the 400/500 error text.
    pub fn start_job(
        &self,
        kind: &str,
        target: &str,
        options: &Value,
    ) -> Result<Value, (u16, String)> {
        let job = self.start_job_handle(kind, target, options)?;
        Ok(job.to_dict())
    }

    /// Same as `start_job`, but hands back the job itself so a terminal front
    /// end can follow its reading.
    pub fn start_job_handle(
        &self,
        kind: &str,
        target: &str,
        options: &Value,
    ) -> Result<std::sync::Arc<Job>, (u16, String)> {
        if !jobs::KINDS.contains(&kind) {
            return Err((
                400,
                format!(
                    "no such thing to run: {}. It is one of: {}. ",
                    py_repr(kind),
                    jobs::KINDS.join(", ")
                )
                .trim_end()
                .to_string(),
            ));
        }
        if !options.is_object() && !options.is_null() {
            let ty = match options {
                Value::Bool(_) => "bool",
                Value::Number(n) if n.is_i64() || n.is_u64() => "int",
                Value::Number(_) => "float",
                Value::String(_) => "str",
                Value::Array(_) => "list",
                _ => "object",
            };
            return Err((
                500,
                format!("AttributeError: '{ty}' object has no attribute 'items'"),
            ));
        }
        let options = if options.is_null() {
            Value::Object(serde_json::Map::new())
        } else {
            options.clone()
        };
        let argv =
            jobs::build_argv(kind, target, &options, &self.root).map_err(|msg| (400, msg))?;
        let (name, appid) = jobs::job_identity(kind, target, &options).map_err(|msg| (400, msg))?;
        let title = format!("{kind} {name}");
        let job = self.jobs.submit(title, kind.to_string(), argv, appid);
        Ok(job)
    }

    fn session_attr(marker: &Value, key: &str) -> String {
        marker
            .get("attrs")
            .and_then(|attrs| attrs.get(key))
            .and_then(Value::as_str)
            .map(py_strip)
            .unwrap_or_default()
    }

    fn lua_session_access(&self) -> String {
        let marker = fixauth_rs::port::load_lua(self.auth_dir_arg()).unwrap_or(Value::Null);
        Self::session_attr(&marker, "access")
    }

    pub fn credential_ready(&self, service: &str) -> bool {
        match service {
            "lua" => {
                !env_trimmed("ZY_FIXES_TOKEN").is_empty()
                    || !fixauth_rs::port::load_lua_token(self.auth_dir_arg())
                        .unwrap_or_default()
                        .is_empty()
                    || !self.lua_session_access().is_empty()
            }
            "ryuu_cookie" => {
                let marker = fixauth_rs::port::load(self.auth_dir_arg()).unwrap_or(Value::Null);
                !Self::session_attr(&marker, "value").is_empty()
            }
            "ryuu_key" => !self.ryuu_key().is_empty(),
            "hubcap" => !self.hubcap_key().is_empty(),
            "upload" => !self.upload_token().is_empty(),
            _ => false,
        }
    }

    pub fn credentials(&self) -> Value {
        let mut out = Vec::new();
        for (id, label, about, env) in CREDENTIALS {
            let from_env = !env.is_empty() && !env_trimmed(env).is_empty();
            out.push(json!({
                "id": id,
                "label": label,
                "about": about,
                "env": env,
                "from_env": from_env,
                "ready": self.credential_ready(id),
            }));
        }
        Value::Array(out)
    }

    pub fn unknown_credential(&self, service: &str) -> String {
        format!(
            "no such credential: {}. It is one of: {}.",
            py_repr(service),
            CREDENTIAL_NAMES
        )
    }

    pub fn folder_answer(&self, raw: &str) -> Value {
        if raw.is_empty() {
            return json!({"refuses": false, "code": "", "path": ""});
        }
        let target = expanduser(raw);
        let code = match guard_destination(Path::new(&target), "download") {
            Some((code, _)) => code,
            None => "",
        };
        json!({"refuses": !code.is_empty(), "code": code, "path": target})
    }

    // -- credentials -----------------------------------------------------

    pub fn store_credential(&self, service: &str, value: &str) -> Result<Value, String> {
        if !CREDENTIALS.iter().any(|(id, _, _, _)| *id == service) {
            return Err(self.unknown_credential(service));
        }
        let pasted = py_strip(value);
        if pasted.is_empty() {
            return Err("no value given".to_string());
        }
        let dir = self.auth_dir_arg();
        let written = match service {
            "lua" => fixauth_rs::port::store_lua_token(pasted, dir).map(|_| ()),
            "ryuu_cookie" => {
                fixauth_rs::port::store(pasted, "ryuu".to_string(), dir, 0.0).map(|_| ())
            }
            "ryuu_key" => fixauth_rs::port::store_ryuu_key(pasted, dir).map(|_| ()),
            "hubcap" => fixauth_rs::port::store_hubcap_key(pasted, dir).map(|_| ()),
            "upload" => fixauth_rs::port::store_upload_token(pasted, dir).map(|_| ()),
            _ => return Err(self.unknown_credential(service)),
        };
        written.map_err(|exc| strip_exception(&exc))?;
        Ok(json!({"stored": true, "service": service, "credentials": self.credentials()}))
    }

    pub fn clear_credential(&self, service: &str) -> Result<Value, String> {
        let dir = self.auth_dir_arg();
        let outcome = match service {
            "lua" => fixauth_rs::port::drop_lua_token(dir),
            "ryuu_cookie" => fixauth_rs::port::logout(dir),
            "ryuu_key" => fixauth_rs::port::drop_ryuu_key(dir),
            "hubcap" => fixauth_rs::port::drop_hubcap_key(dir),
            "upload" => fixauth_rs::port::drop_upload_token(dir),
            _ => return Err(self.unknown_credential(service)),
        };
        let removed = outcome.map_err(|exc| strip_exception(&exc))?;
        Ok(json!({"removed": removed, "service": service, "credentials": self.credentials()}))
    }

    // -- library ---------------------------------------------------------

    pub fn library_file(&self) -> PathBuf {
        library_rs::port::path().unwrap_or_else(|_| {
            home_dir()
                .join(".local")
                .join("share")
                .join("zaku")
                .join("library.jsonl")
        })
    }

    pub fn library_entries(&self) -> Vec<Value> {
        let text = fs::read_to_string(self.library_file()).unwrap_or_default();
        let mut seen: std::collections::BTreeMap<i64, Value> = std::collections::BTreeMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let appid = value.get("appid").and_then(Value::as_i64).unwrap_or(0);
            if appid != 0 {
                seen.insert(appid, value);
            }
        }
        let mut entries: Vec<Value> = Vec::new();
        for (appid, row) in seen {
            let dest = row
                .get("dest")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let there = !dest.is_empty() && Path::new(&dest).is_dir();
            entries.push(json!({
                "appid": appid,
                "name": row.get("name").and_then(Value::as_str).unwrap_or(""),
                "dest": dest,
                "there": there,
                "size_on_disk": row.get("size_on_disk").and_then(Value::as_i64).unwrap_or(0),
                "branch": row.get("branch").and_then(Value::as_str).unwrap_or(""),
                "fetched_at": row.get("fetched_at").and_then(Value::as_str).unwrap_or(""),
                "fix": row.get("fix").cloned().unwrap_or_else(|| json!({})),
            }));
        }
        entries.sort_by(|a, b| {
            let (ta, tb) = (
                !a.get("there").and_then(Value::as_bool).unwrap_or(false),
                !b.get("there").and_then(Value::as_bool).unwrap_or(false),
            );
            ta.cmp(&tb)
                .then_with(|| {
                    a.get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .cmp(b.get("name").and_then(Value::as_str).unwrap_or(""))
                })
                .then_with(|| {
                    a.get("appid")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                        .cmp(&b.get("appid").and_then(Value::as_i64).unwrap_or(0))
                })
        });
        entries
    }

    pub fn add_library(&self, raw: &str) -> Result<Value, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err("no path given".to_string());
        }
        let expanded = expanduser(raw);
        let target = Path::new(&expanded);
        if !target.exists() {
            return Err(format!("{expanded} does not exist"));
        }
        if !target.is_dir() {
            return Err(format!("{expanded} is a file, not a folder"));
        }
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let entry = json!({
            "$object": "Entry",
            "attrs": {
                "appid": 0,
                "name": name,
                "dest": expanded,
                "branch": "",
                "fetched_at": now_rfc3339(),
                "tool_version": "added by hand",
                "size_on_disk": 0,
                "transferred": 0,
                "key_origins": {},
                "depots": [],
                "buildid": 0,
                "build_source": "none",
                "fix": {},
                "status": {},
            }
        });
        library_rs::port::append(entry).map_err(|exc| strip_exception(&exc))?;
        Ok(json!({"added": name, "dest": expanded}))
    }

    // -- packages --------------------------------------------------------

    pub fn packages_dir(&self) -> PathBuf {
        Path::new(&self.root).join("packages")
    }

    pub fn upload(&self, raw: &[u8], name: &str) -> Result<Value, String> {
        let last = name.rsplit(['/', '\\']).next().unwrap_or("");
        let safe = {
            let trimmed = last.trim();
            if trimmed.is_empty() {
                "package".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let ext = Path::new(&safe)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
            .unwrap_or_default();
        if !matches!(ext.as_str(), ".lua" | ".manifest" | ".zip") {
            return Err(format!(
                "{safe} is not a package. zaku takes a <appid>.lua, a .manifest, or the <appid>.zip lua.tools serves."
            ));
        }
        if raw.is_empty() {
            return Err(format!("{safe} is empty"));
        }
        if raw.len() > super::data::MAX_UPLOAD_BYTES {
            return Err(format!(
                "{safe} is {} bytes; the limit is {}. A package is a lua or a manifest -- the depots themselves are downloaded, not uploaded.",
                super::data::commas(raw.len()),
                super::data::commas(super::data::MAX_UPLOAD_BYTES)
            ));
        }
        let target = self.packages_dir().join(&safe);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("could not write {}: {e}", target.display()))?;
        }
        fs::write(&target, raw)
            .map_err(|e| format!("could not write {}: {e}", target.display()))?;
        Ok(json!({"path": target.to_string_lossy(), "name": safe, "bytes": raw.len()}))
    }
}

/// Python `str.strip()`: whitespace plus the ASCII separators `1c`..`1f`.
fn py_strip(text: &str) -> String {
    text.trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '\u{1c}'..='\u{1f}'))
        .to_string()
}

/// Port errors carry the Python class name; routes return `str(exc)`.
fn strip_exception(message: &str) -> String {
    for prefix in [
        "ValueError: ",
        "OSError: ",
        "PermissionError: ",
        "FileNotFoundError: ",
        "TypeError: ",
        "AttributeError: ",
        "UnicodeEncodeError: ",
        "LookupError: ",
    ] {
        if let Some(rest) = message.strip_prefix(prefix) {
            return rest.to_string();
        }
    }
    message.to_string()
}

/// The exit-message suffix `_work` appends when a run exits 1.
#[allow(dead_code)]
pub fn exit_message(kind: &str, code: i32) -> String {
    let mut msg = format!("{kind} exited {code}");
    if code == EXIT_NEEDS_ATTENTION {
        msg.push_str(&format!(
            " ({EXIT_NEEDS_ATTENTION}: something needs attention)"
        ));
    }
    msg
}
