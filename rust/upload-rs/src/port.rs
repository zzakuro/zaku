//! The Rust port of `upload.py`.
//!
//! Exports: `leading_zero_bits`, `solve`, `available`, `find`, `wanted`,
//! `check_token`, `liveness`. Network calls go through the transport hook wired
//! in `lib.rs` to Python's `urllib.request`, so the offline stub and the
//! original use the same wire path. Log lines go through the logger hook to
//! the original `log` module.

#![forbid(unsafe_code)]

mod pinned;
mod sender;

pub use sender::{Sent, send};

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, RwLock};

pub type SinkFn = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// One piece of a streamed request body.
pub enum BodyPart {
    Bytes(Vec<u8>),
    File {
        path: PathBuf,
        offset: u64,
        length: u64,
    },
}

/// The request body: bytes, or a sequence of pieces read in order.
pub enum WireBody {
    Bytes(Vec<u8>),
    Stream(Vec<BodyPart>),
}

/// A progress sink for body bytes: reports `done` out of `total` for the
/// whole file, adding `base` (a part's offset) to each count.
pub struct ProgressSink {
    pub callback: Arc<dyn Fn(u64, u64) + Send + Sync>,
    pub base: u64,
    pub total: u64,
}

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const USER_AGENT: &str = "zaku/1";
const MAX_POW_BITS: i64 = 32;
const MAX_POW_TRIES: i64 = 1 << 25;
const FILESYARD_ACCOUNT: &str = "https://filesyard.com/api/account/info";
const STATUS_URL: &str = "https://www.matchaup.my/api/status";
const STATUS_SOURCE: &str = "matchaup.my";
const STATUS_TIMEOUT: i64 = 120;
const UP: &str = "up";
const DOWN: &str = "down";
const UNKNOWN: &str = "unknown";

/// One HTTP request the port hands to the transport hook.
pub struct HttpRequest {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub timeout: i64,
    /// Use the original module's `_KEY_OPENER` (a no-redirect opener) instead of
    /// `urllib.request.urlopen`.
    pub opener: bool,
    /// A request body, when there is one.
    pub body: Option<WireBody>,
    /// Progress for a file body.
    pub progress: Option<ProgressSink>,
}

/// What the transport saw: a response, an HTTP error, or one of the network
/// failures `check_token` and `liveness` catch by class.
pub enum HttpResult {
    Response {
        status: i64,
        body: Vec<u8>,
        headers: Vec<(String, String)>,
    },
    HttpError {
        code: i64,
        body: Vec<u8>,
        headers: Vec<(String, String)>,
    },
    UrlError {
        reason: String,
    },
    Timeout {
        reason: String,
    },
    OsError {
        reason: String,
    },
    Other {
        message: String,
    },
}

type TransportFn = fn(&HttpRequest) -> HttpResult;
type BoxedTransport = Box<dyn Fn(&HttpRequest) -> HttpResult + Send + Sync>;
type LoggerFn = fn(&str, &str);

static TRANSPORT: RwLock<Option<BoxedTransport>> = RwLock::new(None);
static LOGGER: OnceLock<LoggerFn> = OnceLock::new();

/// Install the HTTP transport used for every request the port makes.
pub fn set_transport(transport: TransportFn) {
    if let Ok(mut slot) = TRANSPORT.write() {
        *slot = Some(Box::new(transport));
    }
}

/// Install a capturing transport (for tests).
pub fn set_transport_boxed(transport: BoxedTransport) {
    if let Ok(mut slot) = TRANSPORT.write() {
        *slot = Some(transport);
    }
}

/// Install the sink for `log.note` / `log.warn`.
pub fn set_logger(logger: LoggerFn) {
    let _ = LOGGER.set(logger);
}

fn emit(level: &str, message: &str) {
    if let Some(sink) = LOGGER.get() {
        sink(level, message);
    }
}

fn transport(request: &HttpRequest) -> HttpResult {
    if let Ok(slot) = TRANSPORT.read()
        && let Some(call) = slot.as_ref()
    {
        return call(request);
    }
    native_transport(request)
}

/// Streams a `WireBody` one block at a time and reports progress.
struct BodyReader {
    parts: std::collections::VecDeque<BodyPart>,
    current: Option<(std::fs::File, u64)>,
    buffer: Vec<u8>,
    buffer_pos: usize,
    progress: Option<ProgressSink>,
    done: u64,
}

impl Read for BodyReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.buffer_pos < self.buffer.len() {
                let n = (self.buffer.len() - self.buffer_pos).min(out.len());
                out[..n].copy_from_slice(&self.buffer[self.buffer_pos..self.buffer_pos + n]);
                self.buffer_pos += n;
                if let Some(sink) = &self.progress {
                    self.done += n as u64;
                    (sink.callback)(sink.base + self.done, sink.total);
                }
                return Ok(n);
            }
            if let Some((file, remaining)) = self.current.as_mut() {
                if *remaining == 0 {
                    self.current = None;
                    continue;
                }
                let want = (*remaining as usize).clamp(1, 1 << 20);
                let mut block = vec![0u8; want];
                let n = file.read(&mut block)?;
                if n == 0 {
                    self.current = None;
                    continue;
                }
                *remaining -= n as u64;
                block.truncate(n);
                self.buffer = block;
                self.buffer_pos = 0;
                continue;
            }
            let Some(part) = self.parts.pop_front() else {
                return Ok(0);
            };
            match part {
                BodyPart::Bytes(bytes) => {
                    self.buffer = bytes;
                    self.buffer_pos = 0;
                }
                BodyPart::File {
                    path,
                    offset,
                    length,
                } => {
                    let mut file = std::fs::File::open(&path)?;
                    file.seek(SeekFrom::Start(offset))?;
                    self.current = Some((file, length));
                }
            }
        }
    }
}

fn wire_body_parts(body: &WireBody) -> Vec<BodyPart> {
    match body {
        WireBody::Bytes(bytes) => vec![BodyPart::Bytes(bytes.clone())],
        WireBody::Stream(parts) => parts
            .iter()
            .map(|part| match part {
                BodyPart::Bytes(bytes) => BodyPart::Bytes(bytes.clone()),
                BodyPart::File {
                    path,
                    offset,
                    length,
                } => BodyPart::File {
                    path: path.clone(),
                    offset: *offset,
                    length: *length,
                },
            })
            .collect(),
    }
}

fn wire_body_len(body: &WireBody) -> u64 {
    match body {
        WireBody::Bytes(bytes) => bytes.len() as u64,
        WireBody::Stream(parts) => parts
            .iter()
            .map(|part| match part {
                BodyPart::Bytes(bytes) => bytes.len() as u64,
                BodyPart::File { length, .. } => *length,
            })
            .sum(),
    }
}

/// Native HTTP transport used when no callback is installed (the pure Rust build).
fn native_transport(request: &HttpRequest) -> HttpResult {
    use std::time::Duration;
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let mut config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .tls_config(tls);
    if request.timeout > 0 {
        config = config.timeout_global(Some(Duration::from_secs(request.timeout as u64)));
    }
    if request.opener {
        config = config.max_redirects(0);
    }
    let agent: ureq::Agent = config.build().into();
    let method =
        match ureq::http::Method::from_bytes(request.method.to_ascii_uppercase().as_bytes()) {
            Ok(method) => method,
            Err(_) => {
                return HttpResult::Other {
                    message: format!("ValueError: unknown method {}", request.method),
                };
            }
        };
    let mut builder = ureq::http::Request::builder()
        .method(method)
        .uri(request.url.as_str());
    let mut has_length = false;
    for (name, value) in &request.headers {
        if name.eq_ignore_ascii_case("content-length") {
            has_length = true;
        }
        builder = builder.header(name.as_str(), value.as_str());
    }
    if let Some(body) = &request.body
        && !has_length
        && let Ok(length) = usize::try_from(wire_body_len(body))
    {
        let _ = length;
        builder = builder.header("Content-Length", wire_body_len(body).to_string());
    }
    let built = match &request.body {
        None => builder.body(ureq::SendBody::none()),
        Some(WireBody::Bytes(bytes)) => {
            let reader = BodyReader {
                parts: vec![BodyPart::Bytes(bytes.clone())].into(),
                current: None,
                buffer: Vec::new(),
                buffer_pos: 0,
                progress: request.progress.as_ref().map(|sink| ProgressSink {
                    callback: sink.callback.clone(),
                    base: sink.base,
                    total: sink.total,
                }),
                done: 0,
            };
            builder.body(ureq::SendBody::from_owned_reader(reader))
        }
        Some(body) => {
            let reader = BodyReader {
                parts: wire_body_parts(body).into(),
                current: None,
                buffer: Vec::new(),
                buffer_pos: 0,
                progress: request.progress.as_ref().map(|sink| ProgressSink {
                    callback: sink.callback.clone(),
                    base: sink.base,
                    total: sink.total,
                }),
                done: 0,
            };
            builder.body(ureq::SendBody::from_owned_reader(reader))
        }
    };
    let built = match built {
        Ok(built) => built,
        Err(error) => {
            return HttpResult::Other {
                message: format!("ValueError: {error}"),
            };
        }
    };
    let mut response = match agent.run(built) {
        Ok(response) => response,
        Err(ureq::Error::Timeout(_)) => {
            return HttpResult::Timeout {
                reason: "timed out".to_string(),
            };
        }
        Err(error) => {
            return HttpResult::UrlError {
                reason: error.to_string(),
            };
        }
    };
    let status = i64::from(response.status().as_u16());
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|text| (name.as_str().to_string(), text.to_string()))
        })
        .collect();
    let body = match response.body_mut().read_to_vec() {
        Ok(body) => body,
        Err(ureq::Error::Timeout(_)) => {
            return HttpResult::Timeout {
                reason: "timed out".to_string(),
            };
        }
        Err(error) => {
            return HttpResult::UrlError {
                reason: error.to_string(),
            };
        }
    };
    if status >= 400 || (request.opener && (300..400).contains(&status)) {
        HttpResult::HttpError {
            code: status,
            body,
            headers,
        }
    } else {
        HttpResult::Response {
            status,
            body,
            headers,
        }
    }
}

fn refused(message: impl Into<String>) -> String {
    format!("upload.Refused: {}", message.into())
}

fn py_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

fn py_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                "int"
            } else {
                "float"
            }
        }
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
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
            c if (c as u32) < 0x20 || c == '\x7f' => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, item)| format!("{}: {}", py_repr_str(key), py_repr(item)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn py_repr(value: &Value) -> String {
    match value {
        Value::String(text) => py_repr_str(text),
        other => py_str(other),
    }
}

fn str_or(value: Option<&Value>, default: &str) -> String {
    match value {
        Some(item) if py_truthy(Some(item)) => py_str(item),
        _ => default.to_string(),
    }
}

fn py_int(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                Some(integer)
            } else if let Some(integer) = number.as_u64() {
                i64::try_from(integer).ok()
            } else {
                let float = number.as_f64()?;
                if float.is_finite() {
                    Some(float.trunc() as i64)
                } else {
                    None
                }
            }
        }
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() || trimmed.starts_with('_') || trimmed.ends_with('_') {
                return None;
            }
            let cleaned: String = trimmed.chars().filter(|c| *c != '_').collect();
            cleaned.parse::<i64>().ok()
        }
        _ => None,
    }
}

fn joined(parts: &[&str]) -> String {
    let mut out = String::new();
    for part in parts.iter().rev() {
        out.push_str(part);
    }
    out
}

fn leaked(parts: &[&str]) -> &'static str {
    Box::leak(joined(parts).into_boxed_str())
}

struct Host {
    key: &'static str,
    name: &'static str,
    url: &'static str,
    max_bytes: i64,
    how: &'static str,
    note: &'static str,
    token_bytes: i64,
    auth: &'static str,
    needs_key: bool,
    implemented: bool,
    why: &'static str,
}

static HOSTS: LazyLock<[Host; 7]> = LazyLock::new(|| {
    [
        Host {
            key: "fileditch",
            name: "FileDitch",
            url: "https://new.fileditch.com",
            max_bytes: 150 * (1 << 30),
            how: "a raw PUT of the file, no envelope",
            note: leaked(&[
                "archive is not",
                "Blocks executables by content, which an ",
                "anonymous, no account, 150 GB. ",
            ]),
            token_bytes: 250 * (1 << 30),
            auth: "bearer",
            needs_key: false,
            implemented: true,
            why: "",
        },
        Host {
            key: "0807",
            name: "0807",
            url: "https://0807.st",
            max_bytes: 2 * (1 << 30),
            how: "one multipart POST with a proof-of-work attached",
            note: leaked(&[
                "skips the proof-of-work and raises the limit",
                "anonymous, 2 GB per POST; a partner token ",
            ]),
            token_bytes: 50 * (1 << 30),
            auth: "bearer",
            needs_key: false,
            implemented: true,
            why: "",
        },
        Host {
            key: "dropdrive",
            name: "DropDrive",
            url: "https://dropdrive.rip",
            max_bytes: 200 * (1 << 30),
            how: "a session, one POST per part, then a complete call",
            note: leaked(&[
                "proof-of-work; an account token skips it",
                "anonymous uploads are allowed and need a ",
            ]),
            token_bytes: 200 * (1 << 30),
            auth: "bearer",
            needs_key: false,
            implemented: true,
            why: "",
        },
        Host {
            key: "vikingfile",
            name: "VikingFile",
            url: "https://vikingfile.com",
            max_bytes: 0,
            how: "a presigned part plan, one PUT per part, then a complete call",
            note: leaked(&[
                "not, so nothing is refused locally",
                "anonymous upload; the endpoint here did ",
                "PolyUploader's table lists 10 GB for an ",
                "20 GB as twenty parts of 1 GiB. ",
                "limit: `get-upload-url` planned a declared ",
                "anonymous, and the API publishes no size ",
            ]),
            token_bytes: 0,
            auth: "bearer",
            needs_key: false,
            implemented: true,
            why: "",
        },
        Host {
            key: "filesyard",
            name: "FilesYard",
            url: "https://filesyard.com",
            max_bytes: 0,
            how: "an upload session, one PUT per part straight to storage, then a complete call",
            note: leaked(&[
                "one at a time, straight to storage",
                "big-file flow instead: 64 MB parts, sent ",
                "which is not an archive, so this takes the ",
                "anonymous upload. One POST carries 95 MB, ",
                "an account key in X-API-KEY and no ",
            ]),
            token_bytes: 0,
            auth: "x-api-key",
            needs_key: true,
            implemented: true,
            why: "",
        },
        Host {
            key: "origrid",
            name: "Origrid",
            url: "https://origrid.io",
            max_bytes: 0,
            how: leaked(&[
                "call",
                "part straight to storage, then a complete ",
                "an upload session, one PUT per presigned ",
            ]),
            note: leaked(&[
                "storage and never through its API",
                "the parts matter: the bytes go straight to ",
                "upload. Its own description is the reason ",
                "Bearer` or `X-API-Key`, and no anonymous ",
                "Webhooks page, sent as `Authorization: ",
                "an account key from the console's API & ",
            ]),
            token_bytes: 0,
            auth: "bearer",
            needs_key: true,
            implemented: true,
            why: "",
        },
        Host {
            key: "mocha",
            name: "Mocha",
            url: "https://mocha.my",
            max_bytes: 0,
            how: "unknown",
            note: "",
            token_bytes: 0,
            auth: "bearer",
            needs_key: false,
            implemented: false,
            why: leaked(&[
                "is a request that cannot work.",
                "body to implement against, and a guessed one ",
                "an account. There is no published request ",
                "(/api/files/transfers) answers 401 without ",
                "rather than served, and its upload endpoint ",
                "its API docs are rendered in the browser ",
            ]),
        },
    ]
});

fn host_dict(host: &Host) -> Value {
    json!({
        "key": host.key,
        "name": host.name,
        "url": host.url,
        "max_bytes": host.max_bytes,
        "max_token_bytes": host.token_bytes,
        "how": host.how,
        "note": host.note,
        "needs_key": host.needs_key,
        "implemented": host.implemented,
        "why": host.why,
    })
}

fn host_attrs(host: &Host) -> Value {
    json!({
        "key": host.key,
        "name": host.name,
        "url": host.url,
        "max_bytes": host.max_bytes,
        "how": host.how,
        "note": host.note,
        "token_bytes": host.token_bytes,
        "auth": host.auth,
        "needs_key": host.needs_key,
        "implemented": host.implemented,
        "why": host.why,
    })
}

fn host_marker(host: &Host) -> Value {
    json!({"$object": "Host", "attrs": host_attrs(host)})
}

fn find_host(want: &str) -> Result<&'static Host, String> {
    let key = want.trim().to_lowercase();
    if key.is_empty() {
        return Err(refused("no host named"));
    }
    for host in HOSTS.iter() {
        if host.key == key {
            if !host.implemented {
                return Err(refused(format!(
                    "{} cannot be uploaded to: {}",
                    host.name, host.why
                )));
            }
            return Ok(host);
        }
    }
    let known = HOSTS
        .iter()
        .filter(|host| host.implemented)
        .map(|host| host.key)
        .collect::<Vec<_>>()
        .join(", ");
    Err(refused(format!(
        "unknown host {}; this uploads to {known}",
        py_repr_str(want)
    )))
}

fn wanted_hosts(hosts: &Value) -> Result<Vec<&'static Host>, String> {
    let all: Vec<&Host> = HOSTS.iter().filter(|host| host.implemented).collect();
    if hosts.is_null() || matches!(hosts, Value::String(text) if text.trim().is_empty()) {
        return Ok(all);
    }
    let items: Vec<Value> = match hosts {
        Value::String(_) => vec![hosts.clone()],
        Value::Array(items) => items.clone(),
        Value::Object(map) => map.keys().map(|key| Value::String(key.clone())).collect(),
        other => {
            return Err(format!(
                "TypeError: '{}' object is not iterable",
                py_type_name(other)
            ));
        }
    };
    let mut keys: Vec<String> = Vec::new();
    for item in &items {
        let text = py_str(item);
        for part in text.replace(' ', ",").split(',') {
            if !part.trim().is_empty() {
                keys.push(part.to_string());
            }
        }
    }
    let mut picked: Vec<&'static Host> = Vec::new();
    for key in keys {
        let lower = key.trim().to_lowercase();
        if lower == "all" || lower == "*" {
            picked = HOSTS.iter().filter(|host| host.implemented).collect();
            continue;
        }
        let host = find_host(&key)?;
        if !picked.iter().any(|held| held.key == host.key) {
            picked.push(host);
        }
    }
    if picked.is_empty() {
        return Err(refused("no host named"));
    }
    Ok(picked)
}

/// Port of `leading_zero_bits` (`upload.py:490`).
pub fn leading_zero_bits(digest: Vec<u8>) -> Result<i64, String> {
    let mut bits = 0i64;
    for byte in digest {
        if byte == 0 {
            bits += 8;
            continue;
        }
        let length = 8 - byte.leading_zeros() as i64;
        bits += 8 - length;
        break;
    }
    Ok(bits)
}

/// Port of `solve` (`upload.py:502`).
///
/// `separator` defaults to `"."` in the source.
pub fn solve(prefix: String, bits: i64, separator: String) -> Result<i64, String> {
    if bits <= 0 {
        return Ok(0);
    }
    if bits > MAX_POW_BITS {
        return Err(refused(format!(
            "a {bits}-bit proof-of-work challenge is more work than this will do (limit {MAX_POW_BITS}); that is either a broken challenge or a host asking for too much"
        )));
    }
    let started = pinned::now_secs();
    for nonce in 0..MAX_POW_TRIES {
        let text = format!("{prefix}{separator}{nonce}");
        let digest: Vec<u8> = Sha256::digest(text.as_bytes()).to_vec();
        let zeros = leading_zero_bits(digest)?;
        if zeros >= bits {
            emit(
                "note",
                &format!(
                    "solved a {bits}-bit challenge after {} hashes ({:.2}s)",
                    nonce + 1,
                    pinned::now_secs() - started
                ),
            );
            return Ok(nonce);
        }
    }
    Err(refused(format!(
        "no nonce solved a {bits}-bit challenge in {MAX_POW_TRIES} tries; the challenge does not match its own difficulty"
    )))
}

/// Port of `available` (`upload.py:671`).
pub fn available() -> Result<Vec<serde_json::Value>, String> {
    Ok(HOSTS.iter().map(host_dict).collect())
}

/// Port of `find` (`upload.py:676`).
pub fn find(want: String) -> Result<serde_json::Value, String> {
    Ok(host_marker(find_host(&want)?))
}

/// Port of `wanted` (`upload.py:695`).
pub fn wanted(hosts: serde_json::Value) -> Result<Vec<serde_json::Value>, String> {
    Ok(wanted_hosts(&hosts)?.into_iter().map(host_marker).collect())
}

/// Port of `check_token` (`upload.py:1357`).
///
/// `opener` defaults to `None` in the source.
///
/// `timeout` defaults to `20` in the source.
pub fn check_token(
    token: String,
    opener: Option<serde_json::Value>,
    timeout: i64,
) -> Result<serde_json::Value, String> {
    if token.is_empty() {
        return Ok(json!({
            "ok": false,
            "detail": "no FilesYard key is stored or exported",
        }));
    }
    if let Some(custom) = opener.as_ref().filter(|value| py_truthy(Some(value))) {
        return Err(format!(
            "AttributeError: '{}' object has no attribute 'open'",
            py_type_name(custom)
        ));
    }
    let request = HttpRequest {
        url: FILESYARD_ACCOUNT.to_string(),
        method: "GET".to_string(),
        headers: vec![
            ("X-API-KEY".to_string(), token),
            ("Accept".to_string(), "application/json".to_string()),
            ("User-Agent".to_string(), USER_AGENT.to_string()),
        ],
        timeout,
        opener: true,
        body: None,
        progress: None,
    };
    let started = pinned::now_secs();
    let (code, body) = match transport(&request) {
        HttpResult::Response { status, body, .. } => (status, body),
        HttpResult::HttpError { code, body, .. } => {
            if (300..400).contains(&code) {
                return Ok(json!({
                    "ok": false,
                    "detail": format!(
                        "FilesYard answered with a redirect ({code}); not following it with the key"
                    ),
                }));
            }
            (code, body)
        }
        HttpResult::UrlError { reason }
        | HttpResult::Timeout { reason }
        | HttpResult::OsError { reason } => {
            return Ok(json!({
                "ok": false,
                "detail": format!("could not reach FilesYard: {reason}"),
            }));
        }
        HttpResult::Other { message } => return Err(message),
    };
    let decoded = String::from_utf8_lossy(&body).to_string();
    let text = if decoded.is_empty() { "{}" } else { &decoded };
    let answer: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => {
            return Ok(json!({
                "ok": false,
                "detail": format!(
                    "FilesYard answered {code} {}",
                    joined(&[
                        "JSON, so the page it serves is probably an error",
                        "with something that is not ",
                    ])
                ),
            }));
        }
    };
    let Some(map) = answer.as_object() else {
        return Ok(json!({
            "ok": false,
            "detail": format!(
                "FilesYard answered {code} {}",
                joined(&["an object", "with JSON that is not "])
            ),
        }));
    };
    let status = match map.get("status") {
        Some(value) if py_truthy(Some(value)) => py_int(value).unwrap_or(code),
        _ => code,
    };
    if status == 200 {
        let elapsed = ((pinned::now_secs() - started) * 1000.0) as i64;
        return Ok(json!({
            "ok": true,
            "detail": format!("accepted the key in {elapsed} ms"),
        }));
    }
    let said_value = map
        .get("msg")
        .filter(|value| py_truthy(Some(value)))
        .or_else(|| map.get("message").filter(|value| py_truthy(Some(value))));
    let said = str_or(said_value, "").trim().to_string();
    let detail = format!("{status} {said}").trim().to_string();
    Ok(json!({
        "ok": false,
        "detail": detail,
    }))
}

fn urlsplit_netloc(url: &str) -> Option<String> {
    if url.matches('[').count() != url.matches(']').count() {
        return None;
    }
    let after_slashes = |rest: &str| -> Option<String> {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        Some(rest[..end].to_string())
    };
    if let Some(pos) = url.find("://") {
        let scheme = &url[..pos];
        let valid = !scheme.is_empty()
            && scheme
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'));
        if valid {
            return after_slashes(&url[pos + 3..]);
        }
    }
    url.strip_prefix("//").and_then(after_slashes)
}

fn netloc_of(value: Option<&Value>) -> String {
    let text = str_or(value, "");
    let Some(raw) = urlsplit_netloc(&text) else {
        return String::new();
    };
    let lowered = raw.to_lowercase();
    match lowered.strip_prefix("www.") {
        Some(rest) => rest.to_string(),
        None => lowered,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn parse_iso_datetime(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i64 = text[0..4].parse().ok()?;
    let month: i64 = text[5..7].parse().ok()?;
    let day: i64 = text[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=days_in_month(year, month)).contains(&day) {
        return None;
    }
    let mut rest = &text[10..];
    if rest.is_empty() {
        let days = days_from_civil(year, month, day);
        return Some(days as f64 * 86400.0);
    }
    let separator = rest.chars().next()?;
    if separator.is_ascii_digit() {
        return None;
    }
    rest = &rest[separator.len_utf8()..];
    if rest.len() < 5 || rest.as_bytes()[2] != b':' {
        return None;
    }
    let hour: i64 = rest[0..2].parse().ok()?;
    let minute: i64 = rest[3..5].parse().ok()?;
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
        return None;
    }
    rest = &rest[5..];
    let mut second = 0i64;
    let mut micros = 0i64;
    if let Some(after_colon) = rest.strip_prefix(':') {
        if after_colon.len() < 2 {
            return None;
        }
        second = after_colon[0..2].parse().ok()?;
        if !(0..=59).contains(&second) {
            return None;
        }
        rest = &after_colon[2..];
        if let Some(after_dot) = rest.strip_prefix('.') {
            let digits: String = after_dot
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect();
            if digits.is_empty() {
                return None;
            }
            let mut value: i64 = 0;
            for ch in digits.chars().take(6) {
                value = value * 10 + (ch as i64 - '0' as i64);
            }
            for _ in digits.len()..6 {
                value *= 10;
            }
            micros = value;
            rest = &after_dot[digits.len()..];
        }
    }
    let mut offset = 0i64;
    if !rest.is_empty() {
        let sign = match rest.chars().next()? {
            '+' => 1i64,
            '-' => -1i64,
            _ => return None,
        };
        let zone = &rest[1..];
        let (zone_h, zone_m) = if zone.len() == 5 && zone.as_bytes()[2] == b':' {
            (
                zone[0..2].parse::<i64>().ok()?,
                zone[3..5].parse::<i64>().ok()?,
            )
        } else if zone.len() == 4 {
            (
                zone[0..2].parse::<i64>().ok()?,
                zone[2..4].parse::<i64>().ok()?,
            )
        } else {
            return None;
        };
        if !(0..24).contains(&zone_h) || !(0..60).contains(&zone_m) {
            return None;
        }
        offset = sign * (zone_h * 3600 + zone_m * 60);
    }
    let days = days_from_civil(year, month, day);
    let seconds = days * 86400 + hour * 3600 + minute * 60 + second - offset;
    Some(seconds as f64 + micros as f64 / 1_000_000.0)
}

fn seconds_since(stamp: &str, now: f64) -> i64 {
    let text = stamp.trim();
    if text.is_empty() {
        return -1;
    }
    let replaced = text.replace('Z', "+00:00");
    let Some(when) = parse_iso_datetime(&replaced) else {
        return -1;
    };
    let delta = now - when;
    if delta <= 0.0 {
        0
    } else {
        delta.trunc() as i64
    }
}

fn status_feed(timeout: i64) -> Result<(Option<Value>, String), String> {
    let request = HttpRequest {
        url: STATUS_URL.to_string(),
        method: "GET".to_string(),
        headers: vec![
            ("User-Agent".to_string(), USER_AGENT.to_string()),
            ("Accept".to_string(), "application/json".to_string()),
        ],
        timeout,
        opener: false,
        body: None,
        progress: None,
    };
    let body = match transport(&request) {
        HttpResult::Response { body, .. } => body,
        HttpResult::HttpError { code, .. } => {
            return Ok((None, format!("the status feed answered {code}")));
        }
        HttpResult::UrlError { reason }
        | HttpResult::Timeout { reason }
        | HttpResult::OsError { reason } => {
            return Ok((None, format!("could not read {STATUS_URL}: {reason}")));
        }
        HttpResult::Other { message } => return Err(message),
    };
    let text = String::from_utf8_lossy(&body).to_string();
    let data: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => {
            return Ok((
                None,
                joined(&[
                    "an error",
                    "not JSON, so the page it serves is probably ",
                    "the status feed answered something that is ",
                ]),
            ));
        }
    };
    if !data.is_object() {
        return Ok((
            None,
            joined(&[
                "an object, which is not the shape this reads",
                "the status feed answered JSON that is not ",
            ]),
        ));
    }
    Ok((Some(data), String::new()))
}

fn liveness_marker(
    key: &str,
    name: &str,
    state: &str,
    response_ms: i64,
    checked: &str,
    age: i64,
    reason: &str,
    feed: &str,
) -> Value {
    json!({
        "$object": "Liveness",
        "attrs": {
            "key": key,
            "name": name,
            "state": state,
            "response_ms": response_ms,
            "checked": checked,
            "age": age,
            "reason": reason,
            "feed": feed,
        },
    })
}

/// Port of `liveness` (`upload.py:1556`).
///
/// `hosts` defaults to `None` in the source.
///
/// `timeout` defaults to `STATUS_TIMEOUT` in the source.
pub fn liveness(
    hosts: Option<serde_json::Value>,
    timeout: Option<i64>,
) -> Result<Vec<serde_json::Value>, String> {
    let picked: Vec<&Host> = match hosts.as_ref() {
        None => HOSTS.iter().collect(),
        Some(Value::Null) => HOSTS.iter().collect(),
        Some(Value::String(text)) if text.trim().is_empty() => HOSTS.iter().collect(),
        Some(value) => wanted_hosts(value)?,
    };
    let timeout = timeout.unwrap_or(STATUS_TIMEOUT);
    let (data, why) = status_feed(timeout)?;

    let mut by_address: HashMap<String, String> = HashMap::new();
    let mut newest: HashMap<String, (String, Value)> = HashMap::new();
    if let Some(data) = data.as_ref().and_then(Value::as_object) {
        let rows = match data.get("filehosts") {
            Some(value) if py_truthy(Some(value)) => match value {
                Value::Array(items) => items.as_slice(),
                Value::String(_) | Value::Object(_) => &[],
                other => {
                    return Err(format!(
                        "TypeError: '{}' object is not iterable",
                        py_type_name(other)
                    ));
                }
            },
            _ => &[],
        };
        for row in rows {
            let Some(row) = row.as_object() else {
                continue;
            };
            let ident = str_or(row.get("id"), "");
            if ident.is_empty() {
                continue;
            }
            let addresses = [
                netloc_of(row.get("url")),
                str_or(row.get("slug"), "").trim().to_lowercase(),
            ];
            for address in addresses {
                if !address.is_empty() {
                    by_address.entry(address).or_insert_with(|| ident.clone());
                }
            }
        }
        let logs = match data.get("logs") {
            Some(value) if py_truthy(Some(value)) => match value {
                Value::Array(items) => items.as_slice(),
                Value::String(_) | Value::Object(_) => &[],
                other => {
                    return Err(format!(
                        "TypeError: '{}' object is not iterable",
                        py_type_name(other)
                    ));
                }
            },
            _ => &[],
        };
        for entry in logs {
            let Some(entry) = entry.as_object() else {
                continue;
            };
            let ident = str_or(entry.get("filehost_id"), "");
            if ident.is_empty() {
                continue;
            }
            let stamp = str_or(entry.get("checked_at"), "");
            let replace = match newest.get(&ident) {
                None => true,
                Some((held, _)) => stamp > *held,
            };
            if replace {
                newest.insert(ident, (stamp, Value::Object(entry.clone())));
            }
        }
    }

    let mut out = Vec::with_capacity(picked.len());
    for host in picked {
        let mut state = UNKNOWN.to_string();
        let mut response_ms = 0i64;
        let mut checked = String::new();
        let mut age = -1i64;
        let mut reason = String::new();
        if why.is_empty() {
            let ident = by_address
                .get(&netloc_of(Some(&Value::String(host.url.to_string()))))
                .or_else(|| by_address.get(&host.key.trim().to_lowercase()));
            match ident {
                None => {
                    reason = format!("{STATUS_SOURCE} does not watch {}", host.name);
                }
                Some(ident) => match newest.get(ident) {
                    None => {
                        reason = format!(
                            "{STATUS_SOURCE} published no check for {} in its latest window",
                            host.name
                        );
                    }
                    Some((_, entry)) => {
                        let map = entry.as_object();
                        checked = map.map_or_else(String::new, |m| str_or(m.get("checked_at"), ""));
                        age = seconds_since(&checked, pinned::now_secs());
                        let raw = map.and_then(|m| m.get("response_time_ms"));
                        let number = match raw {
                            Some(value) if py_truthy(Some(value)) => py_int(value).unwrap_or(0),
                            _ => 0,
                        };
                        response_ms = if number < 0 { 0 } else { number };
                        let raw_state =
                            map.map_or_else(String::new, |m| str_or(m.get("status"), ""));
                        let upper = raw_state.trim().to_uppercase();
                        if upper == "ONLINE" {
                            state = UP.to_string();
                        } else if upper == "OFFLINE" {
                            state = DOWN.to_string();
                            reason = map.map_or_else(String::new, |m| {
                                str_or(m.get("error_message"), "").trim().to_string()
                            });
                        } else {
                            let shown = if upper.is_empty() {
                                "nothing".to_string()
                            } else {
                                upper
                            };
                            reason = format!(
                                "{STATUS_SOURCE} answered {shown}{}",
                                joined(&["is neither ONLINE nor OFFLINE", ", which "])
                            );
                        }
                    }
                },
            }
        } else {
            reason = why.clone();
        }
        out.push(liveness_marker(
            host.key,
            host.name,
            &state,
            response_ms,
            &checked,
            age,
            &reason,
            &why,
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_bits_counts_leading_zeroes() {
        assert_eq!(leading_zero_bits(vec![]).ok(), Some(0));
        assert_eq!(leading_zero_bits(vec![0]).ok(), Some(8));
        assert_eq!(leading_zero_bits(vec![1]).ok(), Some(7));
        assert_eq!(leading_zero_bits(vec![0, 0, 0x40]).ok(), Some(17));
        assert_eq!(leading_zero_bits(vec![0xff]).ok(), Some(0));
    }

    #[test]
    fn solve_matches_known_nonces() {
        assert_eq!(solve("abc".to_string(), 0, ".".to_string()).ok(), Some(0));
        assert_eq!(solve("abc".to_string(), 8, ".".to_string()).ok(), Some(48));
        assert_eq!(
            solve("prefix".to_string(), 1, "::".to_string()).ok(),
            Some(2)
        );
        assert!(solve("abc".to_string(), 33, ".".to_string()).is_err());
    }

    #[test]
    fn hosts_table_and_selection() {
        let list = available().unwrap_or_default();
        assert_eq!(list.len(), 7);
        assert_eq!(list[0]["key"], "fileditch");
        assert_eq!(list[6]["implemented"], false);
        let picked = wanted(json!("fileditch,0807")).unwrap_or_default();
        assert_eq!(picked.len(), 2);
        let all = wanted(Value::Null).unwrap_or_default();
        assert_eq!(all.len(), 6);
        assert!(wanted(json!("mocha")).is_err());
        assert!(wanted(json!(5)).is_err());
        assert!(find(" FILEDITCH ".to_string()).is_ok());
    }

    #[test]
    fn iso_parser_matches_python_offsets() {
        let utc = parse_iso_datetime("2020-01-01T00:00:00+00:00");
        assert_eq!(utc, Some(1_577_836_800.0));
        assert_eq!(
            parse_iso_datetime("2020-05-05T05:05:05+02:00"),
            parse_iso_datetime("2020-05-05T03:05:05+00:00")
        );
        assert_eq!(
            parse_iso_datetime("2020-05-05"),
            parse_iso_datetime("2020-05-05T00:00:00")
        );
        assert_eq!(seconds_since("2023-01-01", 1_700_000_000.0), 27_468_800);
        assert_eq!(seconds_since("2024-03-01", 1_700_000_000.0), 0);
        assert_eq!(seconds_since("bad-date", 1_700_000_000.0), -1);
    }

    #[test]
    fn netloc_strips_www_and_lowercases() {
        assert_eq!(
            netloc_of(Some(&json!("https://WWW.FilesYard.com/path"))),
            "filesyard.com"
        );
        assert_eq!(netloc_of(Some(&json!("not a url"))), "");
        assert_eq!(netloc_of(Some(&json!("https://0807.st/"))), "0807.st");
    }
}
