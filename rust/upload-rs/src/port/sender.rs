//! The upload senders of `upload.py`: `_send_full` through `send`.
//!
//! The port keeps the same per-host contracts, messages and part plans as the
//! original. HTTP goes through the transport hook in `port.rs` so tests stay
//! offline.

use super::*;
use serde_json::Map;

const TIMEOUT: i64 = 60;
const MAX_PARALLEL: i64 = 16;

#[derive(Clone)]
pub struct Ctx {
    pub sink: Option<SinkFn>,
    pub timeout: i64,
    pub parallel: i64,
    pub sleep: bool,
}

impl Ctx {
    fn say(&self, level: &str, text: &str) {
        if let Some(sink) = &self.sink {
            sink(level, text);
        } else {
            emit(level, text);
        }
    }
}

fn py_json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if (c as u32) < 0x80 => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{:04x}", unit));
                }
            }
        }
    }
    out.push('"');
    out
}

/// `json.dumps(value)` with Python's default separators and `ensure_ascii`.
fn py_dumps(value: &Value, sort_keys: bool) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => if *flag { "true" } else { "false" }.to_string(),
        Value::Number(number) => match number.as_i64() {
            Some(integer) if number.is_i64() || number.is_u64() => integer.to_string(),
            _ => number.to_string(),
        },
        Value::String(text) => py_json_string(text),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(|item| py_dumps(item, sort_keys)).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            if sort_keys {
                keys.sort();
            }
            let parts: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}: {}",
                        py_json_string(key),
                        py_dumps(map.get(key).unwrap_or(&Value::Null), sort_keys)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn snippet(value: &Value, limit: usize) -> String {
    py_dumps(value, false).chars().take(limit).collect()
}

fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn quote_path(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        match *byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(*byte as char);
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn urlencode_pairs(pairs: &[(String, String)]) -> String {
    let mut out = Vec::new();
    for (key, value) in pairs {
        let encode = |text: &str| -> String {
            let mut part = String::new();
            for byte in text.as_bytes() {
                match *byte {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                        part.push(*byte as char);
                    }
                    b' ' => part.push('+'),
                    other => part.push_str(&format!("%{other:02X}")),
                }
            }
            part
        };
        out.push(format!("{}={}", encode(key), encode(value)));
    }
    out.join("&")
}

fn size_py(count: i64) -> String {
    let mut value = count.max(0) as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < 1024.0 || unit == "TiB" {
            return if unit == "B" {
                format!("{value:.0} {unit}")
            } else {
                format!("{value:.2} {unit}")
            };
        }
        value /= 1024.0;
    }
    format!("{value:.2} TiB")
}

fn netloc_of_url(url: &str) -> String {
    if let Some(pos) = url.find("://") {
        let rest = &url[pos + 3..];
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        rest[..end].to_string()
    } else {
        String::new()
    }
}

fn urlsplit_host(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let after_user = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    let host_port = after_user;
    if let Some(rest) = host_port.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("").to_lowercase();
    }
    host_port.split(':').next().unwrap_or("").to_lowercase()
}

fn urljoin(base: &str, link: &str) -> String {
    if let Some((scheme, _)) = link.split_once("://")
        && !scheme.is_empty()
    {
        return link.to_string();
    }
    let base_origin = {
        let pos = base.find("://");
        match pos {
            Some(index) => {
                let rest = &base[index + 3..];
                let end = rest.find('/').unwrap_or(rest.len());
                base[..index + 3 + end].to_string()
            }
            None => String::new(),
        }
    };
    if link.starts_with("//") {
        let scheme = base.split_once("://").map(|(s, _)| s).unwrap_or("https");
        return format!("{scheme}:{link}");
    }
    if link.starts_with('/') {
        return format!("{base_origin}{link}");
    }
    if link.is_empty() {
        return base.to_string();
    }
    let base_no_query = base.split(['?', '#']).next().unwrap_or(base);
    match base_no_query.rfind('/') {
        Some(index) => format!("{}{}", &base_no_query[..=index], link),
        None => format!("{base_origin}/{link}"),
    }
}

fn header_value(headers: &[(String, String)], name: &str) -> String {
    for (key, value) in headers {
        if key.eq_ignore_ascii_case(name) {
            return value.trim().to_string();
        }
    }
    String::new()
}

fn retry_after(headers: &[(String, String)]) -> i64 {
    for (key, value) in headers {
        if key.eq_ignore_ascii_case("retry-after") {
            return match value.trim().parse::<i64>() {
                Ok(seconds) => seconds.clamp(1, 60),
                Err(_) => 5,
            };
        }
    }
    5
}

fn message_of(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body).trim().to_string();
    if text.is_empty() {
        return "no message".to_string();
    }
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return squeeze(&text).chars().take(160).collect();
    };
    if let Value::Object(map) = &data {
        for key in ["error", "message", "msg", "detail", "reason"] {
            if let Some(Value::String(value)) = map.get(key)
                && !value.trim().is_empty()
            {
                return value.trim().chars().take(160).collect();
            }
        }
    }
    snippet(&data, 160)
}

struct HttpFail {
    code: i64,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
}

impl HttpFail {
    fn refused(&self, label: &str) -> String {
        let message = message_of(&self.body);
        let wait = {
            let first = header_value(&self.headers, "Retry-After");
            if !first.is_empty() {
                first
            } else {
                header_value(&self.headers, "retry-after")
            }
        };
        let tail = if wait.is_empty() {
            String::new()
        } else {
            format!(" (Retry-After {wait})")
        };
        format!("{label} answered {}{tail}: {message}", self.code)
    }
}

enum SendErr {
    Http(HttpFail),
    Refused(String),
}

type Reply = (i64, Vec<u8>, Vec<(String, String)>);

fn send_full(request: &HttpRequest) -> Result<Reply, SendErr> {
    match transport(request) {
        HttpResult::Response {
            status,
            body,
            headers,
        } => Ok((status, body, headers)),
        HttpResult::HttpError {
            code,
            body,
            headers,
        } => Err(SendErr::Http(HttpFail {
            code,
            body,
            headers,
        })),
        HttpResult::UrlError { reason } | HttpResult::Timeout { reason } => {
            let host = netloc_of_url(&request.url);
            Err(SendErr::Refused(format!(
                "could not reach {host}: {reason}"
            )))
        }
        HttpResult::OsError { reason } => Err(SendErr::Refused(format!(
            "the upload to {} broke: {reason}",
            request.url
        ))),
        HttpResult::Other { message } => Err(SendErr::Refused(message)),
    }
}

fn parse_json_object(raw: &[u8], label: &str) -> Result<Map<String, Value>, String> {
    let text = String::from_utf8_lossy(raw).trim().to_string();
    let data: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => {
            let mut cleaned = squeeze(&text);
            if cleaned.is_empty() {
                cleaned = "an empty body".to_string();
            }
            let cleaned: String = cleaned.chars().take(160).collect();
            return Err(format!(
                "{label} answered something that is not JSON: {}",
                py_repr_str(&cleaned)
            ));
        }
    };
    let Value::Object(map) = data else {
        let head: String = text.chars().take(120).collect();
        return Err(format!(
            "{label} answered JSON that is not an object: {}",
            py_repr_str(&head)
        ));
    };
    if let Some(Value::String(error)) = map.get("error")
        && !error.trim().is_empty()
    {
        return Err(format!("{label}: {}", error.trim()));
    }
    Ok(map)
}

fn once(ctx: &Ctx, build: impl Fn() -> HttpRequest, label: &str) -> Result<Reply, String> {
    match send_full(&build()) {
        Ok(ok) => Ok(ok),
        Err(SendErr::Http(fail)) => {
            if fail.code != 429 {
                return Err(fail.refused(label));
            }
            let wait = retry_after(&fail.headers);
            ctx.say(
                "warn",
                &format!("{label} is rate-limiting this; retrying in {wait}s"),
            );
            if ctx.sleep && wait > 0 {
                std::thread::sleep(std::time::Duration::from_secs(wait as u64));
            }
            match send_full(&build()) {
                Ok(ok) => Ok(ok),
                Err(SendErr::Http(second)) => Err(second.refused(label)),
                Err(SendErr::Refused(message)) => Err(message),
            }
        }
        Err(SendErr::Refused(message)) => Err(message),
    }
}

fn dict_get(map: &Map<String, Value>, key: &str) -> Value {
    map.get(key).cloned().unwrap_or(Value::Null)
}

fn opt_or_str(map: &Map<String, Value>, key: &str, default: &str) -> String {
    match map.get(key) {
        Some(value) if py_truthy(Some(value)) => py_str(value),
        _ => default.to_string(),
    }
}

fn opt_int(map: &Map<String, Value>, key: &str, default: i64) -> i64 {
    match map.get(key) {
        Some(value) if py_truthy(Some(value)) => py_int(value).unwrap_or(default),
        _ => default,
    }
}

fn required_fields(fields: &[(String, Value)]) -> Map<String, Value> {
    let mut map = Map::new();
    for (key, value) in fields {
        map.insert(key.clone(), value.clone());
    }
    map
}

/// `_part_plan`: `(index, offset, length)` for every part.
fn part_plan(parts: i64, part_size: i64, size: i64) -> Vec<(i64, i64, i64)> {
    (0..parts)
        .map(|index| {
            let offset = index * part_size;
            (index, offset, part_size.min(size - offset))
        })
        .collect()
}

/// `_multipart`: stream, content type, length.
fn multipart(
    fields: &[(String, Value)],
    file_field: &str,
    name: &str,
    path: &Path,
    size: i64,
) -> (WireBody, String, i64) {
    let seed = format!("{name}:{size}");
    let digest: Vec<u8> = Sha256::digest(seed.as_bytes()).to_vec();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let boundary = format!("----zaku{}", &hex[..24]);
    let mut opening = String::new();
    for (key, value) in fields {
        opening.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{}\r\n",
            py_str(value)
        ));
    }
    let safe = name.replace(['"', '\r', '\n'], "_");
    opening.push_str(&format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; filename=\"{safe}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    ));
    let closing = format!("\r\n--{boundary}--\r\n");
    let open_bytes = opening.into_bytes();
    let close_bytes = closing.into_bytes();
    let length = open_bytes.len() as i64 + size + close_bytes.len() as i64;
    let body = WireBody::Stream(vec![
        BodyPart::Bytes(open_bytes),
        BodyPart::File {
            path: path.to_path_buf(),
            offset: 0,
            length: size as u64,
        },
        BodyPart::Bytes(close_bytes),
    ]);
    (
        body,
        format!("multipart/form-data; boundary={boundary}"),
        length,
    )
}

/// `_fields`: `(body, content type)` for text fields only.
fn fields_body(fields: &[(String, Value)]) -> (Vec<u8>, String) {
    let map = required_fields(fields);
    let seed = py_dumps(&Value::Object(map), true);
    let digest: Vec<u8> = Sha256::digest(seed.as_bytes()).to_vec();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let boundary = format!("----zaku{}", &hex[..24]);
    let mut out = String::new();
    for (key, value) in fields {
        out.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{}\r\n",
            py_str(value)
        ));
    }
    out.push_str(&format!("--{boundary}--\r\n"));
    (
        out.into_bytes(),
        format!("multipart/form-data; boundary={boundary}"),
    )
}

fn clamp_parallel(parallel: i64) -> i64 {
    parallel.clamp(1, MAX_PARALLEL)
}

struct Progress {
    label: String,
    every: f64,
    started: f64,
    last: Mutex<f64>,
    seen: Mutex<i64>,
    sink: SinkFn,
}

impl Progress {
    fn new(label: &str, _total: i64, sink: SinkFn) -> Arc<Self> {
        Arc::new(Progress {
            label: label.to_string(),
            every: 5.0,
            started: pinned::now_secs(),
            last: Mutex::new(0.0),
            seen: Mutex::new(0),
            sink,
        })
    }

    fn tick(&self, done: i64, total: i64) {
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let done = done.max(*seen);
        *seen = done;
        let now = pinned::now_secs();
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if done < total && now - *last < self.every {
            return;
        }
        *last = now;
        let elapsed = (now - self.started).max(1e-6);
        let rate = done as f64 / elapsed;
        let pct = done * 100 / total.max(1);
        let line = format!(
            "{}: {} of {} ({pct}%) at {}/s",
            self.label,
            size_py(done),
            size_py(total),
            size_py(rate.trunc() as i64)
        );
        drop(seen);
        (self.sink)("say", &line);
    }

    fn callback(self: &Arc<Self>) -> Arc<dyn Fn(u64, u64) + Send + Sync> {
        let me = Arc::clone(self);
        Arc::new(move |done, total| me.tick(done as i64, total as i64))
    }
}

fn progress_sink(progress: Option<&Arc<Progress>>, base: u64, total: i64) -> Option<ProgressSink> {
    progress.map(|p| ProgressSink {
        callback: p.callback(),
        base,
        total: total as u64,
    })
}

#[allow(clippy::too_many_arguments)]
fn send_part(
    ctx: &Ctx,
    path: &Path,
    offset: i64,
    length: i64,
    url: &str,
    method: &str,
    size: i64,
    label: &str,
    progress: Option<&Arc<Progress>>,
    headers: &[(String, String)],
) -> Result<Vec<(String, String)>, String> {
    let mut sent = vec![
        ("Content-Length".to_string(), length.to_string()),
        ("User-Agent".to_string(), USER_AGENT.to_string()),
    ];
    sent.extend(headers.iter().cloned());
    let request = HttpRequest {
        url: url.to_string(),
        method: method.to_string(),
        headers: sent,
        timeout: ctx.timeout,
        opener: false,
        body: Some(WireBody::Stream(vec![BodyPart::File {
            path: path.to_path_buf(),
            offset: offset as u64,
            length: length as u64,
        }])),
        progress: progress_sink(progress, offset as u64, size),
    };
    match send_full(&request) {
        Ok((_, _, answered)) => Ok(answered),
        Err(SendErr::Http(fail)) => Err(fail.refused(label)),
        Err(SendErr::Refused(message)) => Err(message),
    }
}

type Task = Box<dyn FnOnce() -> Result<(), String> + Send>;

fn in_parallel(tasks: Vec<(i64, Task)>, parallel: i64, _label: &str) -> Result<(), String> {
    if tasks.is_empty() {
        return Ok(());
    }
    let count = tasks.len();
    let workers = clamp_parallel(parallel).min(count as i64).max(1) as usize;
    if workers == 1 {
        for (_index, task) in tasks {
            task()?;
        }
        return Ok(());
    }
    let queue: Mutex<Vec<Task>> = Mutex::new(tasks.into_iter().map(|(_, task)| task).collect());
    let failure: Mutex<Option<String>> = Mutex::new(None);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while !stop.load(Ordering::SeqCst) {
                    let task = {
                        let mut slot = queue.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.is_empty() {
                            return;
                        }
                        slot.remove(0)
                    };
                    if let Err(message) = task() {
                        let mut held = failure.lock().unwrap_or_else(|e| e.into_inner());
                        if held.is_none() {
                            *held = Some(message);
                        }
                        stop.store(true, Ordering::SeqCst);
                        return;
                    }
                }
            });
        }
    });
    let held = failure.lock().unwrap_or_else(|e| e.into_inner());
    match held.as_ref() {
        Some(message) => Err(message.clone()),
        None => Ok(()),
    }
}

pub struct Sent {
    pub host: String,
    pub name: String,
    pub size: i64,
    pub url: String,
    pub deletion: String,
    pub ok: bool,
    pub error: String,
    pub notes: Vec<String>,
}

impl Sent {
    fn ok(host: &Host, name: &str, size: i64, url: String) -> Self {
        Sent {
            host: host.name.to_string(),
            name: name.to_string(),
            size,
            url,
            deletion: String::new(),
            ok: true,
            error: String::new(),
            notes: Vec::new(),
        }
    }

    fn failed(host: &Host, name: &str, size: i64, error: String) -> Self {
        Sent {
            host: host.name.to_string(),
            name: name.to_string(),
            size,
            url: String::new(),
            deletion: String::new(),
            ok: false,
            error,
            notes: Vec::new(),
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "host": self.host,
            "name": self.name,
            "size": self.size,
            "url": self.url,
            "deletion": self.deletion,
            "ok": self.ok,
            "error": self.error,
            "notes": self.notes,
        })
    }
}

fn bearer(token: &str) -> Vec<(String, String)> {
    if token.is_empty() {
        Vec::new()
    } else {
        vec![("Authorization".to_string(), format!("Bearer {token}"))]
    }
}

fn get_json_once(
    ctx: &Ctx,
    url: &str,
    headers: Vec<(String, String)>,
    label: &str,
) -> Result<Map<String, Value>, String> {
    let (_code, raw, _headers) = once(
        ctx,
        || HttpRequest {
            url: url.to_string(),
            method: "GET".to_string(),
            headers: headers.clone(),
            timeout: ctx.timeout,
            opener: false,
            body: None,
            progress: None,
        },
        label,
    )?;
    parse_json_object(&raw, label)
}

fn fileditch(
    ctx: &Ctx,
    host: &Host,
    path: &Path,
    name: &str,
    size: i64,
    token: &str,
    progress: &Arc<Progress>,
) -> Result<Sent, String> {
    let url = format!("{}/upload.php?filename={}", host.url, quote_path(name));
    let mut headers = vec![
        (
            "Content-Type".to_string(),
            "application/octet-stream".to_string(),
        ),
        ("Content-Length".to_string(), size.to_string()),
        ("User-Agent".to_string(), USER_AGENT.to_string()),
    ];
    headers.extend(bearer(token));
    let (_code, raw, _answered) = once(
        ctx,
        || HttpRequest {
            url: url.clone(),
            method: "PUT".to_string(),
            headers: headers.clone(),
            timeout: ctx.timeout,
            opener: false,
            body: Some(WireBody::Stream(vec![BodyPart::File {
                path: path.to_path_buf(),
                offset: 0,
                length: size as u64,
            }])),
            progress: progress_sink(Some(progress), 0, size),
        },
        host.name,
    )?;
    let data = parse_json_object(&raw, host.name)?;
    let link = opt_or_str(&data, "url", "");
    let success = data
        .get("success")
        .is_some_and(|value| py_truthy(Some(value)));
    if !success || link.is_empty() {
        return Err(format!(
            "{} accepted the bytes but returned no link: {}",
            host.name,
            snippet(&Value::Object(data), 160)
        ));
    }
    let out_name = opt_or_str(&data, "filename", name);
    let out_size = opt_int(&data, "size", size);
    Ok(Sent::ok(host, &out_name, out_size, link))
}

fn host_0807(
    ctx: &Ctx,
    host: &Host,
    path: &Path,
    name: &str,
    size: i64,
    token: &str,
    progress: &Arc<Progress>,
) -> Result<Sent, String> {
    let mut fields: Vec<(String, Value)> = Vec::new();
    if token.is_empty() {
        let (_code, raw, _headers) = once(
            ctx,
            || HttpRequest {
                url: format!("{}/pow", host.url),
                method: "GET".to_string(),
                headers: vec![("User-Agent".to_string(), USER_AGENT.to_string())],
                timeout: ctx.timeout,
                opener: false,
                body: None,
                progress: None,
            },
            host.name,
        )?;
        let challenge = parse_json_object(&raw, host.name)?;
        for need in ["id", "ts", "bits", "sig"] {
            if !challenge.contains_key(need) {
                return Err(format!(
                    "{} sent a challenge with no {need}: {}",
                    host.name,
                    snippet(&Value::Object(challenge), 160)
                ));
            }
        }
        let bits = py_int(challenge.get("bits").unwrap_or(&Value::Null)).unwrap_or(0);
        let nonce = solve(
            challenge.get("id").map_or_else(String::new, py_str),
            bits,
            ".".to_string(),
        )?;
        fields = vec![
            ("pow_id".to_string(), dict_get(&challenge, "id")),
            ("pow_ts".to_string(), dict_get(&challenge, "ts")),
            ("pow_bits".to_string(), json!(bits)),
            ("pow_sig".to_string(), dict_get(&challenge, "sig")),
            ("pow_nonce".to_string(), json!(nonce)),
        ];
    }
    let (body, kind, length) = multipart(&fields, "file", name, path, size);
    let mut headers = vec![
        ("Content-Type".to_string(), kind),
        ("Content-Length".to_string(), length.to_string()),
        ("User-Agent".to_string(), USER_AGENT.to_string()),
    ];
    headers.extend(bearer(token));
    let (_code, raw, _answered) = once(
        ctx,
        || HttpRequest {
            url: format!("{}/upload", host.url),
            method: "POST".to_string(),
            headers: headers.clone(),
            timeout: ctx.timeout,
            opener: false,
            body: Some(match &body {
                WireBody::Stream(parts) => WireBody::Stream(
                    parts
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
                ),
                WireBody::Bytes(bytes) => WireBody::Bytes(bytes.clone()),
            }),
            progress: progress_sink(Some(progress), 0, size),
        },
        host.name,
    )?;
    let data = parse_json_object(&raw, host.name)?;
    let link = opt_or_str(&data, "url", "");
    if link.is_empty() {
        return Err(format!(
            "{} returned no link: {}",
            host.name,
            snippet(&Value::Object(data), 160)
        ));
    }
    let out_name = opt_or_str(&data, "name", name);
    let out_size = opt_int(&data, "size", size);
    let mut sent = Sent::ok(host, &out_name, out_size, link);
    sent.deletion = opt_or_str(&data, "deletion_url", "");
    Ok(sent)
}

fn dropdrive(
    ctx: &Ctx,
    host: &Host,
    path: &Path,
    name: &str,
    size: i64,
    token: &str,
    progress: &Arc<Progress>,
) -> Result<Sent, String> {
    let auth = bearer(token);
    let get = |route: &str| -> Result<Map<String, Value>, String> {
        let mut headers = vec![("User-Agent".to_string(), USER_AGENT.to_string())];
        headers.extend(auth.iter().cloned());
        get_json_once(ctx, &format!("{}{route}", host.url), headers, host.name)
    };
    let post = |route: &str, payload: Value| -> Result<Map<String, Value>, String> {
        let body = py_dumps(&payload, false).into_bytes();
        let mut headers = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("User-Agent".to_string(), USER_AGENT.to_string()),
        ];
        headers.extend(auth.iter().cloned());
        let (_code, raw, _answered) = once(
            ctx,
            || HttpRequest {
                url: format!("{}{route}", host.url),
                method: "POST".to_string(),
                headers: headers.clone(),
                timeout: ctx.timeout,
                opener: false,
                body: Some(WireBody::Bytes(body.clone())),
                progress: None,
            },
            host.name,
        )?;
        parse_json_object(&raw, host.name)
    };

    let config = get("/api/config")?;
    let limit = opt_int(&config, "maxFileSizeGB", 0) * (1 << 30);
    if limit > 0 && size > limit {
        return Err(format!(
            "{} takes up to {} per file; this one is {}",
            host.name,
            size_py(limit),
            size_py(size)
        ));
    }

    let mut fields: Vec<(String, Value)> = Vec::new();
    if token.is_empty() {
        if matches!(
            config.get("allowAnonymousUploads"),
            Some(Value::Bool(false))
        ) {
            return Err(format!(
                "{} is not accepting anonymous uploads right now; an account token would be needed",
                host.name
            ));
        }
        let challenge = get("/api/upload/pow-challenge")?;
        let text = opt_or_str(&challenge, "challenge", "");
        if text.is_empty() {
            return Err(format!(
                "{} sent a challenge with no challenge value: {}",
                host.name,
                snippet(&Value::Object(challenge), 160)
            ));
        }
        let difficulty = match challenge.get("difficulty") {
            Some(value) if py_truthy(Some(value)) => py_int(value).unwrap_or(0),
            _ => 0,
        };
        let difficulty = if difficulty != 0 {
            difficulty
        } else {
            let from_config = match config.get("powDifficulty") {
                Some(value) if py_truthy(Some(value)) => py_int(value).unwrap_or(0),
                _ => 0,
            };
            if from_config != 0 { from_config } else { 16 }
        };
        let nonce = solve(text.clone(), difficulty, String::new())?;
        fields = vec![
            ("powChallenge".to_string(), Value::String(text)),
            ("powNonce".to_string(), json!(nonce)),
        ];
    }

    let chunk = opt_int(&config, "chunkSizeBytes", 100_000_000);
    let total = ((size + chunk - 1) / chunk).max(1);
    let mut init = Map::new();
    init.insert("fileName".to_string(), Value::String(name.to_string()));
    init.insert("fileSize".to_string(), json!(size));
    init.insert("totalChunks".to_string(), json!(total));
    for (key, value) in fields {
        init.insert(key, value);
    }
    let session = post("/api/upload/init", Value::Object(init))?;
    let session_id = opt_or_str(&session, "sessionId", "");
    let server = opt_or_str(&session, "storageServerUrl", "");
    if session_id.is_empty() || server.is_empty() {
        return Err(format!(
            "{} opened no session: {}",
            host.name,
            snippet(&Value::Object(session), 200)
        ));
    }
    let assigned = opt_int(&session, "chunkSize", chunk);
    if assigned != chunk || ((size + assigned - 1) / assigned).max(1) != total {
        return Err(format!(
            "{} assigned {} parts for a session declared as {total} x {}; sending the wrong number of parts would fail at the end",
            host.name,
            size_py(assigned),
            size_py(chunk)
        ));
    }

    let plan = part_plan(total, chunk, size);
    let server_trimmed = server.trim_end_matches('/').to_string();
    let mut tasks: Vec<(i64, Task)> = Vec::new();
    for (index, offset, length) in plan.iter().copied().take(plan.len().saturating_sub(1)) {
        let url = format!("{server_trimmed}/files/{session_id}/{index}");
        let path = path.to_path_buf();
        let label = host.name.to_string();
        let progress = Arc::clone(progress);
        let ctx = ctx.clone();
        tasks.push((
            index,
            Box::new(move || {
                let headers = vec![(
                    "Content-Type".to_string(),
                    "application/octet-stream".to_string(),
                )];
                send_part(
                    &ctx,
                    &path,
                    offset,
                    length,
                    &url,
                    "POST",
                    size,
                    &label,
                    Some(&progress),
                    &headers,
                )
                .map(|_| ())
            }),
        ));
    }
    in_parallel(tasks, ctx.parallel, host.name)?;
    if let Some(&(index, offset, length)) = plan.last() {
        let mut url = format!("{server_trimmed}/files/{session_id}/{index}");
        if index == total - 1 {
            url.push_str("?last=1");
        }
        let headers = vec![(
            "Content-Type".to_string(),
            "application/octet-stream".to_string(),
        )];
        send_part(
            ctx,
            path,
            offset,
            length,
            &url,
            "POST",
            size,
            host.name,
            Some(progress),
            &headers,
        )?;
    }

    let mut complete = Map::new();
    complete.insert("sessionId".to_string(), Value::String(session_id));
    let done = post("/api/upload/complete", Value::Object(complete))?;
    let link = opt_or_str(&done, "downloadUrl", "");
    if link.is_empty() {
        return Err(format!(
            "{} completed the session but returned no link: {}",
            host.name,
            snippet(&Value::Object(done), 200)
        ));
    }
    let link = urljoin(&format!("{}/", host.url), &link);
    let out_name = opt_or_str(&done, "fileName", name);
    Ok(Sent::ok(host, &out_name, size, link))
}

fn vikingfile(
    ctx: &Ctx,
    host: &Host,
    path: &Path,
    name: &str,
    size: i64,
    token: &str,
    progress: &Arc<Progress>,
) -> Result<Sent, String> {
    let post = |route: &str, fields: &[(String, Value)]| -> Result<Map<String, Value>, String> {
        let (body, kind) = fields_body(fields);
        let (len, headers) = (
            body.len(),
            vec![
                ("Content-Type".to_string(), kind),
                ("Content-Length".to_string(), body.len().to_string()),
                ("User-Agent".to_string(), USER_AGENT.to_string()),
            ],
        );
        let _ = len;
        let (_code, raw, _answered) = once(
            ctx,
            || HttpRequest {
                url: format!("{}{route}", host.url),
                method: "POST".to_string(),
                headers: headers.clone(),
                timeout: ctx.timeout,
                opener: false,
                body: Some(WireBody::Bytes(body.clone())),
                progress: None,
            },
            host.name,
        )?;
        parse_json_object(&raw, host.name)
    };

    let plan = post("/api/get-upload-url", &[("size".to_string(), json!(size))])?;
    let key = opt_or_str(&plan, "key", "");
    let session = opt_or_str(&plan, "uploadId", "");
    let part_size = opt_int(&plan, "partSize", 0);
    let parts = opt_int(&plan, "numberParts", 0);
    let urls = plan.get("urls").cloned().unwrap_or(Value::Null);
    if key.is_empty() || session.is_empty() || part_size == 0 || parts == 0 {
        return Err(format!(
            "{} planned no upload: {}",
            host.name,
            snippet(&Value::Object(plan), 200)
        ));
    }
    let listed_len = match &urls {
        Value::Array(items) => items.len() as i64,
        _ => -1,
    };
    if listed_len < 0 || listed_len != parts {
        let shown = if listed_len >= 0 {
            listed_len.to_string()
        } else {
            "no".to_string()
        };
        return Err(format!(
            "{} planned {parts} parts but listed {shown} URLs; a part with nowhere to go is an upload that stops halfway",
            host.name
        ));
    }
    let expected = ((size + part_size - 1) / part_size).max(1);
    if parts != expected {
        return Err(format!(
            "{} planned {parts} parts of {} for a {} file; that is {expected} parts, and completing it after sending {parts} would fail",
            host.name,
            size_py(part_size),
            size_py(size)
        ));
    }

    let url_items: Vec<String> = match &urls {
        Value::Array(items) => items.iter().map(py_str).collect(),
        _ => Vec::new(),
    };
    let etags: Arc<Mutex<HashMap<i64, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let plan_parts = part_plan(parts, part_size, size);
    let mut tasks: Vec<(i64, Task)> = Vec::new();
    for (index, offset, length) in plan_parts {
        let url = url_items.get(index as usize).cloned().unwrap_or_default();
        let path = path.to_path_buf();
        let label = host.name.to_string();
        let progress = Arc::clone(progress);
        let etags = Arc::clone(&etags);
        let ctx = ctx.clone();
        tasks.push((
            index,
            Box::new(move || {
                let answered = send_part(
                    &ctx,
                    &path,
                    offset,
                    length,
                    &url,
                    "PUT",
                    size,
                    &label,
                    Some(&progress),
                    &[],
                )?;
                let etag = header_value(&answered, "ETag");
                if etag.is_empty() {
                    return Err(format!(
                        "{} took part {} of {parts} without answering an ETag; the completion cannot name a part it cannot identify",
                        label,
                        index + 1
                    ));
                }
                etags
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(index, etag);
                Ok(())
            }),
        ));
    }
    in_parallel(tasks, ctx.parallel, host.name)?;

    let mut fields = vec![
        ("key".to_string(), Value::String(key)),
        ("uploadId".to_string(), Value::String(session)),
        ("name".to_string(), Value::String(name.to_string())),
        ("user".to_string(), Value::String(token.to_string())),
    ];
    let held = etags.lock().unwrap_or_else(|e| e.into_inner());
    for index in 0..parts {
        fields.push((format!("parts[{index}][PartNumber]"), json!(index + 1)));
        fields.push((
            format!("parts[{index}][ETag]"),
            Value::String(held.get(&index).cloned().unwrap_or_default()),
        ));
    }
    drop(held);
    let done = post("/api/complete-upload", &fields)?;
    let link = opt_or_str(&done, "url", "");
    if link.is_empty() {
        return Err(format!(
            "{} completed the upload but returned no link: {}",
            host.name,
            snippet(&Value::Object(done), 200)
        ));
    }
    let landed = match done.get("size") {
        Some(value) if py_truthy(Some(value)) => {
            py_int(value).unwrap_or_else(|| py_str(value).trim().parse().unwrap_or(size))
        }
        _ => size,
    };
    let out_name = opt_or_str(&done, "name", name);
    Ok(Sent::ok(host, &out_name, landed, link))
}

#[allow(clippy::too_many_arguments)]
fn origrid_call(
    ctx: &Ctx,
    host_url: &str,
    label: &str,
    token: &str,
    route: &str,
    payload: Value,
) -> Result<Map<String, Value>, String> {
    let body = py_dumps(&payload, false).into_bytes();
    let headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Accept".to_string(), "application/json".to_string()),
        ("Authorization".to_string(), format!("Bearer {token}")),
        ("User-Agent".to_string(), USER_AGENT.to_string()),
    ];
    let url = format!("{host_url}/api/upload/{route}");
    let (_code, raw, _answered) = once(
        ctx,
        || HttpRequest {
            url: url.clone(),
            method: "POST".to_string(),
            headers: headers.clone(),
            timeout: ctx.timeout,
            opener: false,
            body: Some(WireBody::Bytes(body.clone())),
            progress: None,
        },
        label,
    )?;
    parse_json_object(&raw, label)
}

fn origrid(
    ctx: &Ctx,
    host: &Host,
    path: &Path,
    name: &str,
    size: i64,
    token: &str,
    progress: &Arc<Progress>,
) -> Result<Sent, String> {
    if token.is_empty() {
        return Err(format!(
            "{} has no anonymous upload: its API is driven by a key from its console's API & Webhooks page. Paste it into the Keys view of `zaku web` (it is stored on this machine and never read back), or set $ZAKU_UPLOAD_TOKEN, or pass --token",
            host.name
        ));
    }
    let mut create = Map::new();
    create.insert("name".to_string(), Value::String(name.to_string()));
    create.insert("size".to_string(), json!(size));
    create.insert(
        "contentType".to_string(),
        Value::String("application/octet-stream".to_string()),
    );
    let opened = origrid_call(
        ctx,
        host.url,
        host.name,
        token,
        "create",
        Value::Object(create),
    )?;
    let file_id = opt_or_str(&opened, "fileId", "");
    let key = opt_or_str(&opened, "key", "");
    let upload_id = opt_or_str(&opened, "uploadId", "");
    let part_size = opt_int(&opened, "partSize", 0);
    if file_id.is_empty() || key.is_empty() || upload_id.is_empty() || part_size <= 0 {
        return Err(format!(
            "{} opened no upload: {}",
            host.name,
            snippet(&Value::Object(opened), 200)
        ));
    }

    let parts = ((size + part_size - 1) / part_size).max(1);
    let etags: Arc<Mutex<HashMap<i64, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let plan_parts = part_plan(parts, part_size, size);
    let mut tasks: Vec<(i64, Task)> = Vec::new();
    for (index, offset, length) in plan_parts {
        let number = index + 1;
        let path = path.to_path_buf();
        let label = host.name.to_string();
        let host_url = host.url.to_string();
        let progress = Arc::clone(progress);
        let etags = Arc::clone(&etags);
        let ctx = ctx.clone();
        let key = key.clone();
        let upload_id = upload_id.clone();
        let token = token.to_string();
        tasks.push((
            number,
            Box::new(move || {
                let mut payload = Map::new();
                payload.insert("key".to_string(), Value::String(key.clone()));
                payload.insert("uploadId".to_string(), Value::String(upload_id.clone()));
                payload.insert("partNumber".to_string(), json!(number));
                let step = origrid_call(
                    &ctx,
                    &host_url,
                    &label,
                    &token,
                    "part",
                    Value::Object(payload),
                )?;
                let link = opt_or_str(&step, "url", "");
                let scheme = link
                    .split_once("://")
                    .map(|(scheme, _)| scheme.to_ascii_lowercase())
                    .unwrap_or_default();
                if scheme != "http" && scheme != "https" {
                    let shown: String = link.chars().take(60).collect();
                    let shown = if shown.is_empty() {
                        "nothing".to_string()
                    } else {
                        shown
                    };
                    return Err(format!(
                        "{} presigned no usable URL for part {number} of {parts}: {shown}",
                        label
                    ));
                }
                let answered = send_part(
                    &ctx,
                    &path,
                    offset,
                    length,
                    &link,
                    "PUT",
                    size,
                    &label,
                    Some(&progress),
                    &[],
                )?;
                let etag = header_value(&answered, "ETag");
                if !etag.is_empty() {
                    etags
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(number, etag);
                }
                Ok(())
            }),
        ));
    }
    in_parallel(tasks, ctx.parallel, host.name)?;

    let held = etags.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut named: Vec<Value> = Vec::new();
    for number in 1..=parts {
        let mut entry = Map::new();
        entry.insert("partNumber".to_string(), json!(number));
        if let Some(etag) = held.get(&number)
            && !etag.is_empty()
        {
            entry.insert("etag".to_string(), Value::String(etag.clone()));
        }
        named.push(Value::Object(entry));
    }
    let mut complete = Map::new();
    complete.insert("fileId".to_string(), Value::String(file_id));
    complete.insert("uploadId".to_string(), Value::String(upload_id));
    complete.insert("parts".to_string(), Value::Array(named));
    let done = origrid_call(
        ctx,
        host.url,
        host.name,
        token,
        "complete",
        Value::Object(complete),
    )?;
    let link = opt_or_str(&done, "url", "");
    if link.is_empty() {
        return Err(format!(
            "{} completed the upload but returned no link: {}",
            host.name,
            snippet(&Value::Object(done), 200)
        ));
    }
    let link = urljoin(&format!("{}/", host.url), &link);
    Ok(Sent::ok(host, name, size, link))
}

fn filesyard_storage(url: &str) -> Result<String, String> {
    let scheme = url
        .split_once("://")
        .map(|(scheme, _)| scheme.to_ascii_lowercase())
        .unwrap_or_default();
    let host = urlsplit_host(url);
    let trusted = host == "filesyard.com"
        || host.ends_with(".filesyard.com")
        || host.ends_with(".r2.cloudflarestorage.com");
    if scheme != "https" || !trusted {
        let shown = if host.is_empty() {
            url.chars().take(60).collect::<String>()
        } else {
            host
        };
        return Err(format!(
            "FilesYard handed out an upload link for {shown}, which is not https on its own storage; refusing to send a part of this file there"
        ));
    }
    Ok(url.to_string())
}

fn filesyard_call(
    ctx: &Ctx,
    host_url: &str,
    label: &str,
    token: &str,
    route: &str,
    form: Option<Vec<(String, String)>>,
    payload: Option<Value>,
) -> Result<Value, String> {
    let mut headers = vec![
        ("Accept".to_string(), "application/json".to_string()),
        ("User-Agent".to_string(), USER_AGENT.to_string()),
        ("X-API-KEY".to_string(), token.to_string()),
    ];
    let data: Option<Vec<u8>> = if let Some(fields) = &form {
        headers.push((
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        ));
        Some(urlencode_pairs(fields).into_bytes())
    } else if let Some(body) = &payload {
        headers.push(("Content-Type".to_string(), "application/json".to_string()));
        Some(py_dumps(body, false).into_bytes())
    } else {
        None
    };
    let url = format!("{host_url}/api{route}");
    let method = if data.is_some() { "POST" } else { "GET" };
    let (_code, raw, _answered) = once(
        ctx,
        || HttpRequest {
            url: url.clone(),
            method: method.to_string(),
            headers: headers.clone(),
            timeout: ctx.timeout,
            opener: false,
            body: data.clone().map(WireBody::Bytes),
            progress: None,
        },
        label,
    )?;
    let answer = parse_json_object(&raw, label)?;
    let status = match answer.get("status") {
        Some(value) if py_truthy(Some(value)) => py_int(value).unwrap_or(0),
        _ => 0,
    };
    if status != 200 {
        let said = match answer.get("msg") {
            Some(value) if py_truthy(Some(value)) => py_str(value),
            _ => snippet(&Value::Object(answer), 160),
        };
        let status_text = if status != 0 {
            status.to_string()
        } else {
            "no status".to_string()
        };
        return Err(format!("{label} answered {status_text}: {said}"));
    }
    Ok(answer.get("result").cloned().unwrap_or(Value::Null))
}

fn filesyard(
    ctx: &Ctx,
    host: &Host,
    path: &Path,
    name: &str,
    size: i64,
    token: &str,
    progress: &Arc<Progress>,
) -> Result<Sent, String> {
    if token.is_empty() {
        return Err(format!(
            "{} has no anonymous uploads: its API is driven by an account key. Paste the key from filesyard.com's API keys page into the Keys view of `zaku web` (it is stored on this machine and never read back), or set $ZAKU_UPLOAD_TOKEN, or pass --token",
            host.name
        ));
    }
    let started = filesyard_call(
        ctx,
        host.url,
        host.name,
        token,
        "/upload/big/start",
        Some(vec![
            ("name".to_string(), name.to_string()),
            ("size".to_string(), size.to_string()),
        ]),
        None,
    )?;
    let Value::Object(started_map) = started else {
        return Err(format!(
            "{} started no upload: {}",
            host.name,
            snippet(&started, 160)
        ));
    };
    let upload_id = opt_or_str(&started_map, "upload_id", "");
    let part_size = opt_int(&started_map, "part_size", 0);
    let parts = opt_int(&started_map, "parts_total", 0);
    if upload_id.is_empty() || part_size <= 0 || parts <= 0 {
        return Err(format!(
            "{} started no upload: {}",
            host.name,
            snippet(&Value::Object(started_map), 200)
        ));
    }
    let expected = ((size + part_size - 1) / part_size).max(1);
    if parts != expected {
        return Err(format!(
            "{} planned {parts} parts of {} for a {} file; that is {expected} parts, and completing it after sending {parts} would fail",
            host.name,
            size_py(part_size),
            size_py(size)
        ));
    }

    let mut links: HashMap<i64, String> = HashMap::new();
    let mut first = 1i64;
    while first <= parts {
        let last = parts.min(first + 99);
        let want: Vec<i64> = (first..=last).collect();
        let joined = want
            .iter()
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let plan = filesyard_call(
            ctx,
            host.url,
            host.name,
            token,
            &format!("/upload/big/{upload_id}/parts"),
            Some(vec![("part_numbers".to_string(), joined)]),
            None,
        )?;
        let listed = plan.get("urls").and_then(Value::as_object);
        let Some(listed) = listed else {
            return Err(format!(
                "{} planned {} parts but listed no upload links; a part with nowhere to go is an upload that stops halfway",
                host.name,
                want.len()
            ));
        };
        for number in &want {
            let link = match listed.get(&number.to_string()) {
                Some(value) if py_truthy(Some(value)) => py_str(value),
                _ => String::new(),
            };
            if link.is_empty() {
                return Err(format!(
                    "{} planned {parts} parts and gave no link for part {number}; the upload would stop with {} of them sent",
                    host.name,
                    number - 1
                ));
            }
            links.insert(*number, filesyard_storage(&link)?);
        }
        first += 100;
    }

    let etags: Arc<Mutex<HashMap<i64, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let plan_parts = part_plan(parts, part_size, size);
    let mut tasks: Vec<(i64, Task)> = Vec::new();
    for (index, offset, length) in plan_parts {
        let number = index + 1;
        let link = links.get(&number).cloned().unwrap_or_default();
        let path = path.to_path_buf();
        let label = host.name.to_string();
        let progress = Arc::clone(progress);
        let etags = Arc::clone(&etags);
        let ctx = ctx.clone();
        tasks.push((
            number,
            Box::new(move || {
                let answered = send_part(
                    &ctx,
                    &path,
                    offset,
                    length,
                    &link,
                    "PUT",
                    size,
                    &label,
                    Some(&progress),
                    &[],
                )?;
                let etag = header_value(&answered, "ETag");
                if etag.is_empty() {
                    return Err(format!(
                        "{}'s storage took part {number} of {parts} without answering an ETag; the completion cannot name a part it cannot identify",
                        label
                    ));
                }
                etags
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(number, etag);
                Ok(())
            }),
        ));
    }
    in_parallel(tasks, ctx.parallel, host.name)?;

    let held = etags.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut numbers: Vec<i64> = held.keys().copied().collect();
    numbers.sort_unstable();
    let entries: Vec<Value> = numbers
        .iter()
        .map(|n| {
            json!({
                "part_number": n,
                "etag": held.get(n).cloned().unwrap_or_default(),
            })
        })
        .collect();
    let done = filesyard_call(
        ctx,
        host.url,
        host.name,
        token,
        &format!("/upload/big/{upload_id}/complete"),
        None,
        Some(json!({ "parts": entries })),
    )?;
    let link = match &done {
        Value::Object(map) => opt_or_str(map, "url", ""),
        _ => String::new(),
    };
    if link.is_empty() {
        return Err(format!(
            "{} completed upload {upload_id} but returned no link: {}",
            host.name,
            snippet(&done, 200)
        ));
    }
    let mut sent = Sent::ok(host, name, size, link);
    let code = match &done {
        Value::Object(map) => opt_or_str(map, "file_code", ""),
        _ => String::new(),
    };
    if !code.is_empty() {
        sent.notes.push(format!("file code {code}"));
    }
    Ok(sent)
}

fn dispatch(
    ctx: &Ctx,
    host: &Host,
    path: &Path,
    name: &str,
    size: i64,
    token: &str,
    progress: &Arc<Progress>,
) -> Result<Sent, String> {
    match host.key {
        "fileditch" => fileditch(ctx, host, path, name, size, token, progress),
        "0807" => host_0807(ctx, host, path, name, size, token, progress),
        "dropdrive" => dropdrive(ctx, host, path, name, size, token, progress),
        "vikingfile" => vikingfile(ctx, host, path, name, size, token, progress),
        "filesyard" => filesyard(ctx, host, path, name, size, token, progress),
        "origrid" => origrid(ctx, host, path, name, size, token, progress),
        other => Err(refused(format!("unknown host {other}"))),
    }
}

fn expand_home(raw: &str) -> String {
    if raw == "~" {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return home.to_string_lossy().into_owned();
        }
        return raw.to_string();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return format!("{}/{rest}", home.to_string_lossy());
    }
    raw.to_string()
}

pub fn send(
    path: String,
    hosts: Value,
    token: String,
    dry_run: bool,
    timeout: i64,
    parallel: i64,
    sink: Option<SinkFn>,
) -> Result<Vec<Value>, String> {
    let expanded = expand_home(&path);
    let source = Path::new(&expanded);
    if !source.is_file() {
        return Err(refused(format!("{expanded} is not a file")));
    }
    let size = std::fs::metadata(source).map(|m| m.len()).unwrap_or(0) as i64;
    if size == 0 {
        return Err(refused(format!(
            "{expanded} is empty; there is nothing to upload"
        )));
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let picked = wanted_hosts(&hosts)?;
    let timeout = if timeout > 0 { timeout } else { TIMEOUT };
    let ctx = Ctx {
        sink: sink.clone(),
        timeout,
        parallel,
        sleep: true,
    };
    let log_sink: SinkFn = sink.unwrap_or_else(|| Arc::new(emit));
    let mut results: Vec<Sent> = Vec::new();
    for host in picked {
        let limit = if !token.is_empty() && host.token_bytes != 0 {
            host.token_bytes
        } else {
            host.max_bytes
        };
        if limit > 0 && size > limit {
            let suffix = if token.is_empty() {
                " for an anonymous upload"
            } else {
                ""
            };
            results.push(Sent::failed(
                host,
                &name,
                size,
                format!(
                    "{} is over {}'s limit of {}{suffix}",
                    size_py(size),
                    host.name,
                    size_py(limit)
                ),
            ));
            continue;
        }
        if dry_run {
            ctx.say(
                "say",
                &format!(
                    "would send {name} ({}) to {} -- {}",
                    size_py(size),
                    host.name,
                    host.how
                ),
            );
            let mut sent = Sent::ok(host, &name, size, String::new());
            sent.notes.push(format!("would upload via {}", host.how));
            results.push(sent);
            continue;
        }
        ctx.say(
            "say",
            &format!(
                "sending {name} ({}) to {} -- {}",
                size_py(size),
                host.name,
                host.how
            ),
        );
        let progress = Progress::new(host.name, size, Arc::clone(&log_sink));
        let started = pinned::now_secs();
        match dispatch(&ctx, host, source, &name, size, &token, &progress) {
            Err(message) => results.push(Sent::failed(host, &name, size, message)),
            Ok(mut sent) => {
                sent.notes
                    .push(format!("{:.1}s", pinned::now_secs() - started));
                results.push(sent);
            }
        }
    }
    Ok(results.iter().map(Sent::to_value).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{HttpRequest, HttpResult, set_transport_boxed};
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempFile {
        path: PathBuf,
    }

    impl TempFile {
        fn new(name: &str, bytes: &[u8]) -> TempFile {
            let dir = std::env::temp_dir().join(format!(
                "zaku-upload-test-{}-{}",
                std::process::id(),
                TEMP_COUNTER.fetch_add(1, AtomicOrdering::SeqCst)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            TempFile { path }
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            if let Some(parent) = self.path.parent() {
                let _ = std::fs::remove_dir_all(parent);
            }
        }
    }

    #[derive(Clone)]
    struct Seen {
        method: String,
        url: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    fn read_body(body: &Option<WireBody>) -> Vec<u8> {
        let mut out = Vec::new();
        let Some(body) = body else {
            return out;
        };
        let parts = match body {
            WireBody::Bytes(bytes) => vec![BodyPart::Bytes(bytes.clone())],
            WireBody::Stream(parts) => parts
                .iter()
                .map(|part| match part {
                    BodyPart::Bytes(bytes) => BodyPart::Bytes(bytes.clone()),
                    BodyPart::File {
                        path,
                        offset,
                        length,
                    } => {
                        let data = std::fs::read(path).unwrap();
                        let start = *offset as usize;
                        BodyPart::Bytes(data[start..start + *length as usize].to_vec())
                    }
                })
                .collect(),
        };
        for part in parts {
            if let BodyPart::Bytes(bytes) = part {
                out.extend_from_slice(&bytes);
            }
        }
        out
    }

    fn record(seen: &Arc<Mutex<Vec<Seen>>>, request: &HttpRequest) {
        seen.lock().unwrap().push(Seen {
            method: request.method.clone(),
            url: request.url.clone(),
            headers: request.headers.clone(),
            body: read_body(&request.body),
        });
    }

    fn header<'a>(headers: &'a [(String, String)], name: &str) -> &'a str {
        headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .unwrap_or("")
    }

    fn ok_json(body: &str, headers: Vec<(String, String)>) -> HttpResult {
        HttpResult::Response {
            status: 200,
            body: body.as_bytes().to_vec(),
            headers,
        }
    }

    #[test]
    fn fileditch_puts_the_raw_file_with_bearer() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let file = TempFile::new("a.bin", b"hello world");
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        set_transport_boxed(Box::new(move |request| {
            record(&sink_seen, request);
            ok_json(
                r#"{"success":true,"url":"https://new.fileditch.com/x","filename":"a.bin","size":11}"#,
                Vec::new(),
            )
        }));
        let messages: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_messages = Arc::clone(&messages);
        let sink: SinkFn = Arc::new(move |level, text| {
            sink_messages
                .lock()
                .unwrap()
                .push(format!("{level}:{text}"));
        });
        let rows = send(
            file.path.to_string_lossy().to_string(),
            json!("fileditch"),
            "tok".to_string(),
            false,
            5,
            1,
            Some(sink),
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["ok"], true);
        assert_eq!(rows[0]["host"], "FileDitch");
        assert_eq!(rows[0]["url"], "https://new.fileditch.com/x");
        assert_eq!(rows[0]["size"], 11);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "PUT");
        assert_eq!(
            seen[0].url,
            "https://new.fileditch.com/upload.php?filename=a.bin"
        );
        assert_eq!(header(&seen[0].headers, "Authorization"), "Bearer tok");
        assert_eq!(header(&seen[0].headers, "Content-Length"), "11");
        assert_eq!(seen[0].body, b"hello world");
        let messages = messages.lock().unwrap();
        assert!(messages.iter().any(|m| m.contains("sending a.bin")));
    }

    #[test]
    fn dry_run_reports_the_plan_without_a_request() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let file = TempFile::new("a.bin", b"abc");
        let called = Arc::new(AtomicUsize::new(0));
        let sink_called = Arc::clone(&called);
        set_transport_boxed(Box::new(move |_request| {
            sink_called.fetch_add(1, AtomicOrdering::SeqCst);
            ok_json("{}", Vec::new())
        }));
        let messages: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_messages = Arc::clone(&messages);
        let sink: SinkFn = Arc::new(move |level, text| {
            sink_messages
                .lock()
                .unwrap()
                .push(format!("{level}:{text}"));
        });
        let rows = send(
            file.path.to_string_lossy().to_string(),
            json!("fileditch,0807"),
            String::new(),
            true,
            5,
            1,
            Some(sink),
        )
        .unwrap();
        assert_eq!(called.load(AtomicOrdering::SeqCst), 0);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["ok"], true);
        assert_eq!(rows[1]["host"], "0807");
        assert!(
            rows[1]["notes"][0]
                .as_str()
                .unwrap()
                .starts_with("would upload via ")
        );
        let messages = messages.lock().unwrap();
        assert!(messages[0].contains("would send a.bin (3 B) to FileDitch"));
    }

    #[test]
    fn upload_0807_solves_the_challenge_and_posts_multipart() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let file = TempFile::new("b.bin", b"12345");
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        set_transport_boxed(Box::new(move |request| {
            record(&sink_seen, request);
            if request.url.ends_with("/pow") {
                ok_json(r#"{"id":"abc","ts":"1","bits":0,"sig":"s"}"#, Vec::new())
            } else {
                ok_json(
                    r#"{"url":"https://0807.st/f/1","name":"b.bin","size":5,"deletion_url":"https://0807.st/del"}"#,
                    Vec::new(),
                )
            }
        }));
        let rows = send(
            file.path.to_string_lossy().to_string(),
            json!("0807"),
            String::new(),
            false,
            5,
            1,
            None,
        )
        .unwrap();
        assert_eq!(rows[0]["url"], "https://0807.st/f/1");
        assert_eq!(rows[0]["deletion"], "https://0807.st/del");
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].url, "https://0807.st/pow");
        assert_eq!(seen[1].method, "POST");
        assert_eq!(seen[1].url, "https://0807.st/upload");
        let text = String::from_utf8_lossy(&seen[1].body).to_string();
        assert!(text.contains("name=\"pow_nonce\"\r\n\r\n0\r\n"));
        assert!(text.contains("name=\"file\"; filename=\"b.bin\""));
        assert!(text.ends_with("--\r\n"));
        let length: usize = header(&seen[1].headers, "Content-Length").parse().unwrap();
        assert_eq!(length, seen[1].body.len());
    }

    #[test]
    fn dropdrive_sends_parts_and_last_last() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let file = TempFile::new("c.bin", b"0123456789");
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        set_transport_boxed(Box::new(move |request| {
            record(&sink_seen, request);
            if request.url.ends_with("/api/config") {
                ok_json(
                    r#"{"maxFileSizeGB":0,"allowAnonymousUploads":true,"chunkSizeBytes":4,"powDifficulty":0}"#,
                    Vec::new(),
                )
            } else if request.url.ends_with("/api/upload/pow-challenge") {
                ok_json(r#"{"challenge":"c","difficulty":0}"#, Vec::new())
            } else if request.url.ends_with("/api/upload/init") {
                ok_json(
                    r#"{"sessionId":"s1","storageServerUrl":"https://srv.example/","chunkSize":4}"#,
                    Vec::new(),
                )
            } else if request.url.ends_with("/api/upload/complete") {
                ok_json(r#"{"downloadUrl":"/d/abc","fileName":"c.bin"}"#, Vec::new())
            } else {
                ok_json("{}", Vec::new())
            }
        }));
        let rows = send(
            file.path.to_string_lossy().to_string(),
            json!("dropdrive"),
            String::new(),
            false,
            5,
            2,
            None,
        )
        .unwrap();
        assert_eq!(rows[0]["url"], "https://dropdrive.rip/d/abc");
        let seen = seen.lock().unwrap();
        let parts: Vec<&Seen> = seen
            .iter()
            .filter(|s| s.url.contains("/files/s1/"))
            .collect();
        assert_eq!(parts.len(), 3);
        let mut bodies: Vec<(String, Vec<u8>)> = parts
            .iter()
            .map(|s| (s.url.clone(), s.body.clone()))
            .collect();
        bodies.sort();
        assert_eq!(bodies[0].0, "https://srv.example/files/s1/0");
        assert_eq!(bodies[0].1, b"0123");
        assert_eq!(bodies[1].0, "https://srv.example/files/s1/1");
        assert_eq!(bodies[1].1, b"4567");
        assert_eq!(bodies[2].0, "https://srv.example/files/s1/2?last=1");
        assert_eq!(bodies[2].1, b"89");
        let complete = seen
            .iter()
            .find(|s| s.url.ends_with("/api/upload/complete"))
            .unwrap();
        assert!(String::from_utf8_lossy(&complete.body).contains("\"sessionId\": \"s1\""));
    }

    #[test]
    fn vikingfile_names_parts_by_etag() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let file = TempFile::new("d.bin", b"abcde");
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        set_transport_boxed(Box::new(move |request| {
            record(&sink_seen, request);
            if request.url.ends_with("/api/get-upload-url") {
                ok_json(
                    r#"{"key":"k","uploadId":"u","partSize":5,"numberParts":1,"urls":["https://v.example/p0"]}"#,
                    Vec::new(),
                )
            } else if request.url.starts_with("https://v.example/") {
                ok_json("", vec![("ETag".to_string(), "\"etag0\"".to_string())])
            } else {
                ok_json(
                    r#"{"url":"https://v.example/f","name":"d.bin","size":"5"}"#,
                    Vec::new(),
                )
            }
        }));
        let rows = send(
            file.path.to_string_lossy().to_string(),
            json!("vikingfile"),
            "acct".to_string(),
            false,
            5,
            1,
            None,
        )
        .unwrap();
        assert_eq!(rows[0]["url"], "https://v.example/f");
        let seen = seen.lock().unwrap();
        let put = seen
            .iter()
            .find(|s| s.url == "https://v.example/p0")
            .unwrap();
        assert_eq!(put.method, "PUT");
        assert_eq!(header(&put.headers, "Authorization"), "");
        let complete = seen
            .iter()
            .find(|s| s.url.ends_with("/api/complete-upload"))
            .unwrap();
        let body = String::from_utf8_lossy(&complete.body).to_string();
        assert!(body.contains("name=\"parts[0][PartNumber]\"\r\n\r\n1\r\n"));
        assert!(body.contains("name=\"parts[0][ETag]\"\r\n\r\n\"etag0\"\r\n"));
    }

    #[test]
    fn filesyard_needs_a_key_and_uses_the_big_file_flow() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let file = TempFile::new("e.bin", b"abcdefgh");
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        set_transport_boxed(Box::new(move |request| {
            record(&sink_seen, request);
            if request.url.ends_with("/api/upload/big/start") {
                ok_json(
                    r#"{"status":200,"result":{"upload_id":"u1","part_size":4,"parts_total":2}}"#,
                    Vec::new(),
                )
            } else if request.url.ends_with("/parts") {
                ok_json(
                    r#"{"status":200,"result":{"urls":{"1":"https://s3.filesyard.com/p1","2":"https://s3.filesyard.com/p2"}}}"#,
                    Vec::new(),
                )
            } else if request.url.ends_with("/complete") {
                ok_json(
                    r#"{"status":200,"result":{"url":"https://filesyard.com/f","file_code":"fc"}}"#,
                    Vec::new(),
                )
            } else {
                ok_json("", vec![("ETag".to_string(), "\"e\"".to_string())])
            }
        }));
        let err = send(
            file.path.to_string_lossy().to_string(),
            json!("filesyard"),
            String::new(),
            false,
            5,
            1,
            None,
        )
        .unwrap();
        assert_eq!(err[0]["ok"], false);
        assert!(
            err[0]["error"]
                .as_str()
                .unwrap()
                .contains("has no anonymous uploads")
        );

        let rows = send(
            file.path.to_string_lossy().to_string(),
            json!("filesyard"),
            "key".to_string(),
            false,
            5,
            1,
            None,
        )
        .unwrap();
        assert_eq!(rows[0]["ok"], true);
        assert_eq!(rows[0]["url"], "https://filesyard.com/f");
        assert_eq!(rows[0]["notes"][0], "file code fc");
        let seen = seen.lock().unwrap();
        let api_calls: Vec<&Seen> = seen
            .iter()
            .filter(|s| s.url.contains("/api/upload/"))
            .collect();
        assert!(!api_calls.is_empty());
        for call in api_calls {
            assert_eq!(header(&call.headers, "X-API-KEY"), "key");
        }
        let part = seen
            .iter()
            .find(|s| s.url == "https://s3.filesyard.com/p1")
            .unwrap();
        assert_eq!(header(&part.headers, "X-API-KEY"), "");
        let complete = seen.iter().find(|s| s.url.ends_with("/complete")).unwrap();
        let body = String::from_utf8_lossy(&complete.body).to_string();
        assert_eq!(
            body,
            "{\"parts\": [{\"part_number\": 1, \"etag\": \"\\\"e\\\"\"}, {\"part_number\": 2, \"etag\": \"\\\"e\\\"\"}]}"
        );
    }

    #[test]
    fn origrid_refuses_without_a_key_and_joins_relative_links() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let file = TempFile::new("f.bin", b"1234");
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        set_transport_boxed(Box::new(move |request| {
            record(&sink_seen, request);
            if request.url.ends_with("/create") {
                ok_json(
                    r#"{"fileId":"f","key":"k","uploadId":"u","partSize":4}"#,
                    Vec::new(),
                )
            } else if request.url.ends_with("/part") {
                ok_json(r#"{"url":"https://or.example/p0"}"#, Vec::new())
            } else {
                ok_json(r#"{"url":"/d/9f24a"}"#, Vec::new())
            }
        }));
        let rows = send(
            file.path.to_string_lossy().to_string(),
            json!("origrid"),
            String::new(),
            false,
            5,
            1,
            None,
        )
        .unwrap();
        assert_eq!(rows[0]["ok"], false);
        assert!(
            rows[0]["error"]
                .as_str()
                .unwrap()
                .contains("has no anonymous upload")
        );

        let rows = send(
            file.path.to_string_lossy().to_string(),
            json!("origrid"),
            "tok".to_string(),
            false,
            5,
            1,
            None,
        )
        .unwrap();
        assert_eq!(rows[0]["ok"], true);
        assert_eq!(rows[0]["url"], "https://origrid.io/d/9f24a");
        let seen = seen.lock().unwrap();
        let put = seen
            .iter()
            .find(|s| s.url == "https://or.example/p0")
            .unwrap();
        assert_eq!(header(&put.headers, "Authorization"), "");
        let complete = seen.iter().find(|s| s.url.ends_with("/complete")).unwrap();
        let body = String::from_utf8_lossy(&complete.body).to_string();
        assert_eq!(
            body,
            "{\"fileId\": \"f\", \"uploadId\": \"u\", \"parts\": [{\"partNumber\": 1}]}"
        );
    }

    #[test]
    fn refusals_quote_the_host_message_and_retry_honours_header() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(
            message_of(br#"{"msg":"Invalid or used sess_id"}"#),
            "Invalid or used sess_id"
        );
        assert_eq!(message_of(b"  not json   message  "), "not json message");
        assert_eq!(message_of(b""), "no message");
        let fail = HttpFail {
            code: 403,
            body: b"{\"msg\":\"no\"}".to_vec(),
            headers: vec![("retry-after".to_string(), "7".to_string())],
        };
        assert_eq!(
            fail.refused("Host"),
            "Host answered 403 (Retry-After 7): no"
        );
        assert_eq!(retry_after(&fail.headers), 7);
        assert_eq!(retry_after(&[]), 5);

        let calls = Arc::new(AtomicUsize::new(0));
        let sink_calls = Arc::clone(&calls);
        set_transport_boxed(Box::new(move |_request| {
            if sink_calls.fetch_add(1, AtomicOrdering::SeqCst) == 0 {
                HttpResult::HttpError {
                    code: 429,
                    body: b"slow down".to_vec(),
                    headers: vec![("Retry-After".to_string(), "9".to_string())],
                }
            } else {
                ok_json("ok", Vec::new())
            }
        }));
        let ctx = Ctx {
            sink: None,
            timeout: 5,
            parallel: 1,
            sleep: false,
        };
        let (code, body, _) = once(
            &ctx,
            || HttpRequest {
                url: "https://h.example/x".to_string(),
                method: "GET".to_string(),
                headers: Vec::new(),
                timeout: 5,
                opener: false,
                body: None,
                progress: None,
            },
            "Host",
        )
        .unwrap();
        assert_eq!(code, 200);
        assert_eq!(body, b"ok");
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 2);
    }

    #[test]
    fn part_plan_keeps_the_last_part_short() {
        assert_eq!(part_plan(3, 4, 10), vec![(0, 0, 4), (1, 4, 4), (2, 8, 2)]);
        assert_eq!(part_plan(1, 10, 5), vec![(0, 0, 5)]);
        assert_eq!(
            urljoin("https://dropdrive.rip/", "/d/x"),
            "https://dropdrive.rip/d/x"
        );
        assert_eq!(
            urljoin("https://dropdrive.rip/", "https://a/b"),
            "https://a/b"
        );
        assert_eq!(clamp_parallel(999), 16);
        assert_eq!(clamp_parallel(0), 1);
    }
}
