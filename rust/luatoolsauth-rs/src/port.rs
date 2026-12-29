//! The Rust port of `luatoolsauth.py`.
#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};
use std::sync::OnceLock;

mod pinned;

pub const API_BASE: &str = "https://lua.tools";
pub const SUPABASE_URL: &str = "https://db.lua.tools";
pub const SUPABASE_ANON_KEY: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpYXQiOjE3NzYwMzkzNzYsImV4cCI6MTg5MzQ1NjAwMCwicm9sZSI6ImFub24iLCJpc3MiOiJzdXBhYmFzZSJ9.f_-K38u3odjltP-g_67FVmG32Vg-_-k-lNBvIaVUVBM";
pub const USER_AGENT: &str = "zaku/1 (+https://localhost)";
pub const TIMEOUT: i64 = 30;
pub const REFRESH_MARGIN: i64 = 120;
pub const CODE_LENGTH: usize = 6;
pub const USERINFO: &str = "https://db.lua.tools/auth/v1/user";
pub const CHECK_TIMEOUT: i64 = 15;

#[derive(Debug)]
pub enum HttpError {
    Network(String),
    Other(String),
}

pub type HttpFn = fn(
    &str,
    &str,
    &[(String, String)],
    Option<&[u8]>,
    i64,
    Option<usize>,
    Option<usize>,
) -> Result<(i64, Vec<u8>), HttpError>;

static HTTP: OnceLock<HttpFn> = OnceLock::new();

pub fn set_http(fetcher: HttpFn) {
    let _ = HTTP.set(fetcher);
}

fn login_failed(message: impl Into<String>) -> String {
    format!("luatoolsauth.LoginFailed: {}", message.into())
}

fn py_space(c: char) -> bool {
    matches!(
        c,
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

fn py_strip(text: &str) -> String {
    text.trim_matches(py_space).to_string()
}

fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn py_repr(value: &Value) -> String {
    match value {
        Value::String(s) => {
            let mut out = String::from("'");
            for c in s.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\'' => out.push_str("\\'"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c => out.push(c),
                }
            }
            out.push('\'');
            out
        }
        other => py_str(other),
    }
}

fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, item)| {
                    format!(
                        "{}: {}",
                        py_repr(&Value::String(key.clone())),
                        py_repr(item)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn py_str_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(item) if py_truthy(item) => py_str(item),
        _ => String::new(),
    }
}

fn py_or_chain<'a>(values: &[Option<&'a Value>]) -> Option<&'a Value> {
    for value in values {
        if let Some(item) = value
            && py_truthy(item)
        {
            return Some(item);
        }
    }
    None
}

fn py_str_chain(values: &[Option<&Value>]) -> String {
    py_or_chain(values).map(py_str).unwrap_or_default()
}

fn parse_py_float(text: &str) -> Option<f64> {
    let stripped = py_strip(text);
    if stripped.is_empty() {
        return None;
    }
    let lower = stripped.to_ascii_lowercase();
    let (sign, rest) = if let Some(rest) = lower.strip_prefix('+') {
        (1.0, rest)
    } else if let Some(rest) = lower.strip_prefix('-') {
        (-1.0, rest)
    } else {
        (1.0, lower.as_str())
    };
    match rest {
        "inf" | "infinity" => return Some(sign * f64::INFINITY),
        "nan" => return Some(f64::NAN),
        _ => {}
    }
    let bytes = rest.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'_'
            && (index == 0
                || index + 1 >= bytes.len()
                || !bytes[index - 1].is_ascii_digit()
                || !bytes[index + 1].is_ascii_digit())
        {
            return None;
        }
    }
    let mut cleaned = rest.replace('_', "");
    if cleaned.starts_with('.') {
        cleaned.insert(0, '0');
    }
    if cleaned.ends_with('.') {
        cleaned.push('0');
    }
    cleaned.parse::<f64>().ok().map(|value| sign * value)
}

fn py_float(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => parse_py_float(s),
        _ => None,
    }
}

fn float_value(value: f64) -> Value {
    if value.is_nan() {
        json!({"$num": "NaN"})
    } else if value.is_infinite() {
        json!({"$num": if value > 0.0 { "Infinity" } else { "-Infinity" }})
    } else if value == 0.0 && value.is_sign_negative() {
        json!({"$num": "-0"})
    } else {
        json!(value)
    }
}

fn json_object(body: &[u8]) -> Map<String, Value> {
    let text = String::from_utf8_lossy(body);
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

struct Session {
    access: String,
    refresh: Value,
    expires_at: f64,
    email: String,
    display_name: String,
    extra: Map<String, Value>,
}

impl Session {
    fn marker(&self) -> Value {
        let mut attrs = Map::new();
        attrs.insert("access".to_string(), Value::String(self.access.clone()));
        attrs.insert("refresh".to_string(), self.refresh.clone());
        attrs.insert("expires_at".to_string(), float_value(self.expires_at));
        attrs.insert("email".to_string(), Value::String(self.email.clone()));
        attrs.insert(
            "display_name".to_string(),
            Value::String(self.display_name.clone()),
        );
        attrs.insert("extra".to_string(), Value::Object(self.extra.clone()));
        let mut out = Map::new();
        out.insert("$object".to_string(), Value::String("Session".to_string()));
        out.insert("attrs".to_string(), Value::Object(attrs));
        Value::Object(out)
    }
}

fn session_from(payload: &Map<String, Value>) -> Session {
    let access = py_strip(&py_str_or_empty(payload.get("access_token")));
    let refresh = Value::String(py_strip(&py_str_or_empty(payload.get("refresh_token"))));
    let mut expires_at = 0.0;
    if payload.get("expires_in").is_some_and(py_truthy) {
        if let Some(value) = payload.get("expires_in").and_then(py_float) {
            expires_at = pinned::now_secs() + value;
        } else {
            expires_at = 0.0;
        }
    } else if payload.get("expires_at").is_some_and(py_truthy) {
        if let Some(value) = payload.get("expires_at").and_then(py_float) {
            expires_at = value;
        } else {
            expires_at = 0.0;
        }
    }

    let empty = Map::new();
    let user = payload
        .get("user")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let meta = user
        .get("user_metadata")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let claims = meta
        .get("custom_claims")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let name = py_or_chain(&[
        claims.get("global_name"),
        meta.get("full_name"),
        meta.get("name"),
    ]);
    let display_name = name
        .filter(|value| py_truthy(value))
        .map(py_str)
        .unwrap_or_default();
    let email = py_str_or_empty(user.get("email"));
    let token_type = payload
        .get("token_type")
        .cloned()
        .unwrap_or_else(|| Value::String(String::new()));
    let provider = user
        .get("app_metadata")
        .and_then(Value::as_object)
        .and_then(|map| map.get("provider"))
        .cloned()
        .unwrap_or_else(|| Value::String(String::new()));
    let mut extra = Map::new();
    extra.insert("token_type".to_string(), token_type);
    extra.insert("provider".to_string(), provider);

    Session {
        access,
        refresh,
        expires_at,
        email,
        display_name,
        extra,
    }
}

fn http_request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    timeout: i64,
    success_limit: Option<usize>,
    error_limit: Option<usize>,
) -> Result<(i64, Vec<u8>), HttpError> {
    if let Some(fetcher) = HTTP.get() {
        return fetcher(
            method,
            url,
            headers,
            body,
            timeout,
            success_limit,
            error_limit,
        );
    }
    native_http(
        method,
        url,
        headers,
        body,
        timeout,
        success_limit,
        error_limit,
    )
}

fn native_http(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    timeout: i64,
    success_limit: Option<usize>,
    error_limit: Option<usize>,
) -> Result<(i64, Vec<u8>), HttpError> {
    let mut encoded: Vec<(String, Vec<u8>)> = Vec::with_capacity(headers.len());
    let mut high_bytes = false;
    for (name, value) in headers {
        let mut bytes = Vec::with_capacity(value.len());
        for (position, ch) in value.chars().enumerate() {
            let code = ch as u32;
            if code > 0xFF {
                let shown = if code <= 0xFFFF {
                    format!("\\u{code:04x}")
                } else {
                    format!("\\U{code:08x}")
                };
                return Err(HttpError::Other(format!(
                    "UnicodeEncodeError: 'latin-1' codec can't encode character '{shown}' in position {position}: ordinal not in range(256)"
                )));
            }
            bytes.push(code as u8);
        }
        if bytes.iter().any(|byte| *byte >= 0x80) {
            high_bytes = true;
        }
        encoded.push((name.clone(), bytes));
    }
    let (status, mut bytes) = if high_bytes {
        raw_https_request(method, url, &encoded, body, timeout)?
    } else {
        ureq_https_request(method, url, &encoded, body, timeout)?
    };
    let limit = if (200..300).contains(&status) {
        success_limit
    } else {
        error_limit
    };
    if let Some(limit) = limit {
        bytes.truncate(limit);
    }
    Ok((status, bytes))
}

fn ureq_https_request(
    method: &str,
    url: &str,
    headers: &[(String, Vec<u8>)],
    body: Option<&[u8]>,
    timeout: i64,
) -> Result<(i64, Vec<u8>), HttpError> {
    use std::time::Duration;
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let mut config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .tls_config(tls);
    if timeout > 0 {
        config = config.timeout_global(Some(Duration::from_secs(timeout as u64)));
    }
    let agent: ureq::Agent = config.build().into();
    let upper = method.to_ascii_uppercase();
    let parsed_method = match ureq::http::Method::from_bytes(upper.as_bytes()) {
        Ok(value) => value,
        Err(_) => {
            return Err(HttpError::Other(format!(
                "ValueError: unknown method {method}"
            )));
        }
    };
    let mut builder = ureq::http::Request::builder()
        .method(parsed_method)
        .uri(url);
    for (name, value) in headers {
        let header_value = match ureq::http::HeaderValue::from_bytes(value) {
            Ok(value) => value,
            Err(error) => return Err(HttpError::Other(format!("ValueError: {error}"))),
        };
        builder = builder.header(name.as_str(), header_value);
    }
    let payload = body.map(|bytes| bytes.to_vec()).unwrap_or_default();
    let built = match builder.body(payload) {
        Ok(built) => built,
        Err(error) => return Err(HttpError::Other(format!("ValueError: {error}"))),
    };
    let mut response = match agent.run(built) {
        Ok(response) => response,
        Err(ureq::Error::Timeout(_)) => return Err(HttpError::Network("timed out".to_string())),
        Err(error) => return Err(HttpError::Network(error.to_string())),
    };
    let status = i64::from(response.status().as_u16());
    let bytes = match response.body_mut().read_to_vec() {
        Ok(bytes) => bytes,
        Err(error) => return Err(HttpError::Network(error.to_string())),
    };
    Ok((status, bytes))
}

fn raw_https_request(
    method: &str,
    url: &str,
    headers: &[(String, Vec<u8>)],
    body: Option<&[u8]>,
    timeout: i64,
) -> Result<(i64, Vec<u8>), HttpError> {
    use std::io::{Read, Write};
    use std::net::ToSocketAddrs;
    use std::time::Duration;
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| HttpError::Other(format!("ValueError: unknown url type: {url}")))?;
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    let host = authority.split(':').next().unwrap_or(authority);
    let port = authority
        .split_once(':')
        .and_then(|(_, port)| port.parse::<u16>().ok())
        .unwrap_or(443);
    let timeout_dur = (timeout > 0).then(|| Duration::from_secs(timeout as u64));
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|error| HttpError::Network(error.to_string()))?
        .next()
        .ok_or_else(|| HttpError::Network("could not resolve host".to_string()))?;
    let stream = match timeout_dur {
        Some(duration) => std::net::TcpStream::connect_timeout(&addr, duration),
        None => std::net::TcpStream::connect(addr),
    }
    .map_err(|error| HttpError::Network(error.to_string()))?;
    let _ = stream.set_read_timeout(timeout_dur);
    let _ = stream.set_write_timeout(timeout_dur);
    let connector = native_tls::TlsConnector::builder()
        .build()
        .map_err(|error| HttpError::Network(error.to_string()))?;
    let mut tls = connector
        .connect(host, stream)
        .map_err(|error| HttpError::Network(error.to_string()))?;
    let mut request = Vec::new();
    request.extend_from_slice(format!("{method} {path} HTTP/1.1\r\n").as_bytes());
    request.extend_from_slice(format!("Host: {authority}\r\n").as_bytes());
    request.extend_from_slice(b"Accept-Encoding: identity\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.extend_from_slice(name.as_bytes());
        request.extend_from_slice(b": ");
        request.extend_from_slice(value);
        request.extend_from_slice(b"\r\n");
    }
    if let Some(bytes) = body {
        request.extend_from_slice(format!("Content-Length: {}\r\n", bytes.len()).as_bytes());
    }
    request.extend_from_slice(b"\r\n");
    if let Some(bytes) = body {
        request.extend_from_slice(bytes);
    }
    tls.write_all(&request)
        .map_err(|error| HttpError::Network(error.to_string()))?;
    let _ = tls.flush();
    let mut response = Vec::new();
    tls.read_to_end(&mut response)
        .map_err(|error| HttpError::Network(error.to_string()))?;
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| HttpError::Network("malformed response".to_string()))?;
    let head = String::from_utf8_lossy(&response[..split]);
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<i64>().ok())
        .ok_or_else(|| HttpError::Network("malformed status".to_string()))?;
    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim();
            if name == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            }
            if name == "content-length" {
                content_length = value.parse::<usize>().ok();
            }
        }
    }
    let raw_body = &response[split + 4..];
    let body_bytes = if chunked {
        decode_chunked(raw_body)?
    } else if let Some(length) = content_length {
        raw_body[..raw_body.len().min(length)].to_vec()
    } else {
        raw_body.to_vec()
    };
    Ok((status, body_bytes))
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>, HttpError> {
    let mut out = Vec::new();
    loop {
        let line_end = data
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or_else(|| HttpError::Network("malformed chunked body".to_string()))?;
        let size_text = std::str::from_utf8(&data[..line_end])
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| HttpError::Network("malformed chunk size".to_string()))?;
        data = &data[line_end + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size + 2 {
            return Err(HttpError::Network("truncated chunk".to_string()));
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Ok(out)
}

fn post(url: &str, payload: &Value, apikey: bool) -> Result<(i64, Vec<u8>), String> {
    let data = serde_json::to_string(payload).map_err(|e| format!("TypeError: {e}"))?;
    let mut headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("User-Agent".to_string(), USER_AGENT.to_string()),
        ("Accept".to_string(), "application/json".to_string()),
    ];
    if apikey {
        headers.push(("apikey".to_string(), SUPABASE_ANON_KEY.to_string()));
    }
    match http_request(
        "POST",
        url,
        &headers,
        Some(data.as_bytes()),
        TIMEOUT,
        None,
        None,
    ) {
        Ok(result) => Ok(result),
        Err(HttpError::Network(error)) => {
            Err(login_failed(format!("could not reach {url}: {error}")))
        }
        Err(HttpError::Other(error)) => Err(error),
    }
}

pub fn check_token(token: String) -> Result<Value, String> {
    let value = py_strip(&token);
    if value.is_empty() {
        let mut out = Map::new();
        out.insert("ok".to_string(), Value::Bool(false));
        out.insert(
            "detail".to_string(),
            Value::String("no lua.tools token is set, so there is nothing to ask".to_string()),
        );
        return Ok(Value::Object(out));
    }
    let headers = vec![
        ("apikey".to_string(), SUPABASE_ANON_KEY.to_string()),
        ("Authorization".to_string(), format!("Bearer {value}")),
        ("Accept".to_string(), "application/json".to_string()),
        ("User-Agent".to_string(), USER_AGENT.to_string()),
    ];
    let (status, body) = match http_request(
        "GET",
        USERINFO,
        &headers,
        None,
        CHECK_TIMEOUT,
        Some(65536),
        Some(4096),
    ) {
        Ok(result) => result,
        Err(HttpError::Network(error)) => {
            let mut out = Map::new();
            out.insert("ok".to_string(), Value::Bool(false));
            out.insert(
                "detail".to_string(),
                Value::String(format!("could not reach {SUPABASE_URL}: {error}")),
            );
            return Ok(Value::Object(out));
        }
        Err(HttpError::Other(error)) => return Err(error),
    };
    let payload = json_object(&body);
    let mut out = Map::new();
    if status == 200 {
        let email = py_str_or_empty(payload.get("email"));
        let detail = if !email.is_empty() {
            format!("accepted, signed in as {email}")
        } else {
            "the token is accepted".to_string()
        };
        out.insert("ok".to_string(), Value::Bool(true));
        out.insert("detail".to_string(), Value::String(detail));
    } else {
        let reason = py_str_chain(&[
            payload.get("msg"),
            payload.get("error_description"),
            payload.get("error"),
        ]);
        let mut detail = format!("refused: HTTP {status}");
        if !reason.is_empty() {
            detail.push(' ');
            detail.push_str(&reason);
        }
        out.insert("ok".to_string(), Value::Bool(false));
        out.insert("detail".to_string(), Value::String(detail));
    }
    Ok(Value::Object(out))
}

pub fn normalise_code(code: String) -> Result<String, String> {
    let text = py_strip(&code).to_uppercase().replace(' ', "");
    let length = text.chars().count();
    if length != CODE_LENGTH {
        return Err(login_failed(format!(
            "a lua.tools login code is {CODE_LENGTH} characters; that is {length}. Run `/login` in the LuaTools Discord bot and paste the code it gives you."
        )));
    }
    Ok(text)
}

pub fn redeem_code(code: String) -> Result<String, String> {
    let text = normalise_code(code)?;
    let (status, body) = post(
        &format!("{API_BASE}/api/auth/code/redeem"),
        &json!({"code": text}),
        false,
    )?;
    if status == 410 {
        return Err(login_failed(
            "that code has expired. `/login` issues one valid for five minutes; run `/login` again for a new one.",
        ));
    }
    if status == 400 || status == 404 {
        return Err(login_failed(format!(
            "lua.tools did not accept that code (HTTP {status}). It is single-use, so a code that has already been redeemed is refused here too. Run `/login` again for a new one."
        )));
    }
    if status != 200 {
        return Err(login_failed(format!(
            "the code redemption answered HTTP {status}"
        )));
    }
    let payload = json_object(&body);
    let token = py_strip(&py_str_or_empty(payload.get("token")));
    if token.is_empty() {
        return Err(login_failed(
            "lua.tools accepted the code but sent no token back. The endpoint answers `{\"token\": ...}`; anything else is a change on their side.",
        ));
    }
    Ok(token)
}

pub fn verify_magic_token(token: String) -> Result<Value, String> {
    let magic = py_strip(&token);
    if magic.is_empty() {
        return Err(login_failed(
            "no token to verify; the code redemption returned none",
        ));
    }
    let (status, body) = post(
        &format!("{SUPABASE_URL}/auth/v1/verify"),
        &json!({"type": "magiclink", "token_hash": magic}),
        true,
    )?;
    if status != 200 {
        return Err(login_failed(format!(
            "lua.tools' auth service rejected the redeemed code (HTTP {status})"
        )));
    }
    let session = session_from(&json_object(&body));
    if session.access.is_empty() {
        return Err(login_failed(
            "lua.tools' auth service returned a session with no access token",
        ));
    }
    Ok(session.marker())
}

pub fn refresh(session: Value) -> Result<Value, String> {
    let refresh_value = match &session {
        Value::Object(map) => {
            if let (Some(Value::String(class)), Some(Value::Object(attrs))) =
                (map.get("$object"), map.get("attrs"))
            {
                if class == "Session" {
                    attrs
                        .get("refresh")
                        .cloned()
                        .unwrap_or_else(|| Value::String(String::new()))
                } else if let Some(value) = attrs.get("refresh") {
                    value.clone()
                } else {
                    return Err(format!(
                        "AttributeError: '{class}' object has no attribute 'refresh'"
                    ));
                }
            } else if map.contains_key("$tuple") {
                return Err("AttributeError: 'tuple' object has no attribute 'refresh'".to_string());
            } else if map.contains_key("$set") {
                return Err("AttributeError: 'set' object has no attribute 'refresh'".to_string());
            } else if map.contains_key("$bytes") {
                return Err("AttributeError: 'bytes' object has no attribute 'refresh'".to_string());
            } else if map.contains_key("$path") {
                return Err("AttributeError: 'Path' object has no attribute 'refresh'".to_string());
            } else {
                return Err("AttributeError: 'dict' object has no attribute 'refresh'".to_string());
            }
        }
        Value::Null => {
            return Err("AttributeError: 'NoneType' object has no attribute 'refresh'".to_string());
        }
        Value::String(_) => {
            return Err("AttributeError: 'str' object has no attribute 'refresh'".to_string());
        }
        Value::Array(_) => {
            return Err("AttributeError: 'list' object has no attribute 'refresh'".to_string());
        }
        Value::Bool(_) => {
            return Err("AttributeError: 'bool' object has no attribute 'refresh'".to_string());
        }
        Value::Number(number) => {
            let kind = if number.is_i64() || number.is_u64() {
                "int"
            } else {
                "float"
            };
            return Err(format!(
                "AttributeError: '{kind}' object has no attribute 'refresh'"
            ));
        }
    };
    if !py_truthy(&refresh_value) {
        return Err(login_failed(
            "no refresh token stored, so this session cannot be renewed. Sign in again with `zaku auth luatools --code`.",
        ));
    }
    let (status, body) = post(
        &format!("{SUPABASE_URL}/auth/v1/token?grant_type=refresh_token"),
        &json!({"refresh_token": refresh_value.clone()}),
        true,
    )?;
    if status != 200 {
        return Err(login_failed(format!(
            "lua.tools refused to renew the session (HTTP {status}). It has probably been revoked; sign in again."
        )));
    }
    let renewed = session_from(&json_object(&body));
    if renewed.access.is_empty() {
        return Err(login_failed("the renewal returned no access token"));
    }
    if py_truthy(&renewed.refresh) {
        Ok(renewed.marker())
    } else {
        let kept = Session {
            access: renewed.access,
            refresh: refresh_value,
            expires_at: renewed.expires_at,
            email: renewed.email,
            display_name: renewed.display_name,
            extra: renewed.extra,
        };
        Ok(kept.marker())
    }
}

pub fn sign_in(code: String) -> Result<Value, String> {
    let token = redeem_code(code)?;
    verify_magic_token(token)
}
