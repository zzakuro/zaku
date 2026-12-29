//! The Rust port of `filesyard_upload.py`.
//!
//! Exports: `api`, `checked_url`, `put_part`, `md5_hex`, `human`, `verify_stored_parts`.
//! The port is native. The default `python-module` build keeps one test seam:
//! `crate::offline` routes HTTP through Python urllib only when the offline
//! fixture asks for it.
#![forbid(unsafe_code)]

#[rustfmt::skip]
mod inner {
use md5::{Digest, Md5};
use serde_json::{Map, Value, json};
use std::io::{Read, Seek, SeekFrom};
use ureq as _;

pub(crate) const API: &str = "https://filesyard.com/api";
const TRUSTED_HOSTS: [&str; 1] = ["filesyard.com"];
const TRUSTED_SUFFIXES: [&str; 2] = [".r2.cloudflarestorage.com", ".filesyard.com"];
const HASHABLE_MARKERS: [&str; 9] = ["$bytes", "$num", "$float", "$int", "$utf16", "$codepoints", "$path", "$date", "$datetime"];

fn has_kind(map: &Map<String, Value>, keys: &[&str]) -> bool { map.len() == 1 && keys.iter().any(|key| map.contains_key(*key)) }

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType", Value::Bool(_) => "bool",
        Value::Number(n) => if n.is_f64() { "float" } else { "int" },
        Value::String(_) => "str", Value::Array(_) => "list",
        Value::Object(map) => {
            if has_kind(map, &["$bytes"]) { return "bytes"; }
            if has_kind(map, &["$tuple"]) { return "tuple"; }
            if has_kind(map, &["$set"]) { return "set"; }
            if has_kind(map, &["$num", "$float"]) { return "float"; }
            if has_kind(map, &["$int"]) { return "int"; }
            if has_kind(map, &["$utf16", "$codepoints"]) { return "str"; }
            if has_kind(map, &["$path"]) && matches!(map.get("$path"), Some(Value::String(_))) { return "WindowsPath"; }
            "dict"
        }
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false, Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(), Value::Array(a) => !a.is_empty(),
        Value::Object(map) => {
            if map.len() == 1 {
                for key in ["$bytes", "$tuple", "$set", "$dict", "$utf16", "$codepoints"] {
                    if let Some(Value::Array(a)) = map.get(key) { return !a.is_empty(); }
                }
                if let Some(s) = map.get("$num").and_then(Value::as_str) { return matches!(s, "NaN" | "Infinity" | "-Infinity"); }
                if let Some(s) = map.get("$int").and_then(Value::as_str) { return s.trim_start_matches(['+', '-']).chars().any(|c| c != '0'); }
                if let Some(s) = map.get("$float").and_then(Value::as_str) { return s.parse::<f64>().map(|x| x != 0.0).unwrap_or(true); }
                if let Some(Value::Object(inner)) = map.get("$object") { return !inner.is_empty(); }
            }
            !map.is_empty()
        }
    }
}

fn py_repr_string(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::new(); out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"), '\n' => out.push_str("\\n"), '\r' => out.push_str("\\r"), '\t' => out.push_str("\\t"),
            c if c == quote => { out.push('\\'); out.push(c); }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(quote); out
}

fn py_bytes_repr(bytes: &[u8]) -> String {
    let mut out = String::from("b'");
    for &c in bytes {
        match c {
            b'\\' => out.push_str("\\\\"), b'\'' => out.push_str("\\'"), b'\n' => out.push_str("\\n"), b'\r' => out.push_str("\\r"), b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(c as char),
            _ => out.push_str(&format!("\\x{c:02x}")),
        }
    }
    out.push('\''); out
}

fn py_float_repr(x: f64) -> String {
    if x.is_nan() { "nan".into() } else if x.is_infinite() { if x > 0.0 { "inf".into() } else { "-inf".into() } } else { format!("{x:?}") }
}

fn py_repr(value: &Value) -> String {
    match value { Value::String(text) => py_repr_string(text), other => py_str(other) }
}

fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".into(), Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        Value::Number(n) => if n.is_f64() { py_float_repr(n.as_f64().unwrap_or(f64::NAN)) } else { n.to_string() },
        Value::String(text) => text.clone(),
        Value::Array(items) => format!("[{}]", items.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Value::Object(map) => {
            if map.len() == 1 {
                if let Some(Value::Array(bytes)) = map.get("$bytes") {
                    return py_bytes_repr(&bytes.iter().filter_map(Value::as_u64).map(|b| b as u8).collect::<Vec<u8>>());
                }
                if let Some(s) = map.get("$num").and_then(Value::as_str) {
                    return match s { "NaN" => "nan".into(), "Infinity" => "inf".into(), "-Infinity" => "-inf".into(), "-0" => "-0.0".into(), _ => s.into() };
                }
                if let Some(s) = map.get("$int").and_then(Value::as_str) { return s.into(); }
                if let Some(s) = map.get("$float").and_then(Value::as_str) { return s.into(); }
                if let Some(Value::Object(inner)) = map.get("$object") { return py_str(&Value::Object(inner.clone())); }
            }
            format!("{{{}}}", map.iter().map(|(k, v)| format!("{}: {}", py_repr_string(k), py_repr(v))).collect::<Vec<_>>().join(", "))
        }
    }
}

fn fatal(text: &str) -> String { format!("filesyard_upload.Fatal: {text}") }
fn api_err(text: &str) -> String { format!("filesyard_upload.ApiError: {text}") }

fn py_sleep(seconds: f64) {
    #[cfg(feature = "python-module")]
    if crate::offline::is_enabled() { return; }
    if seconds > 0.0 { std::thread::sleep(std::time::Duration::from_secs_f64(seconds)); }
}

fn query_plus(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        match *byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => out.push(*byte as char),
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn py_json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""), '\\' => out.push_str("\\\\"), '\n' => out.push_str("\\n"), '\r' => out.push_str("\\r"), '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"), '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if (c as u32) < 0x80 => out.push(c),
            c => { let mut units = [0u16; 2]; for unit in c.encode_utf16(&mut units) { out.push_str(&format!("\\u{:04x}", unit)); } }
        }
    }
    out.push('"'); out
}

fn py_json_dumps(value: &Value) -> String {
    match value {
        Value::Null => "null".into(), Value::Bool(b) => if *b { "true" } else { "false" }.into(),
        Value::Number(n) => n.to_string(),
        Value::String(text) => py_json_string(text),
        Value::Array(items) => format!("[{}]", items.iter().map(py_json_dumps).collect::<Vec<_>>().join(", ")),
        Value::Object(map) => {
            if map.len() == 1 {
                if let Some(Value::String(raw)) = map.get("$int") { return raw.clone(); }
                if let Some(Value::String(raw)) = map.get("$float") { return raw.clone(); }
                if let Some(Value::String(raw)) = map.get("$num") {
                    return match raw.as_str() { "NaN" => "NaN".into(), "Infinity" => "Infinity".into(), "-Infinity" => "-Infinity".into(), other => other.into() };
                }
            }
            format!("{{{}}}", map.iter().map(|(k, v)| format!("{}: {}", py_json_string(k), py_json_dumps(v))).collect::<Vec<_>>().join(", "))
        }
    }
}

fn is_py_tuple(item: &Value) -> bool { matches!(item, Value::Object(m) if m.len() == 1 && m.contains_key("$tuple")) }

fn unpack_pair(item: &Value) -> Result<(Value, Value), String> {
    let parts: Vec<Value> = match item {
        Value::Object(m) if m.len() == 1 && let Some(Value::Array(a)) = m.get("$tuple") => a.clone(),
        Value::Array(a) => a.clone(),
        Value::String(s) => s.chars().map(|c| Value::String(c.to_string())).collect(),
        Value::Object(m) if m.len() == 1 && let Some(Value::Array(a)) = m.get("$bytes") => a.iter().filter_map(Value::as_u64).map(|b| json!(b as u8)).collect(),
        other => return Err(format!("TypeError: cannot unpack non-iterable {} object", type_name(other))),
    };
    if parts.len() == 2 { Ok((parts[0].clone(), parts[1].clone())) }
    else if parts.len() < 2 { Err(format!("ValueError: not enough values to unpack (expected 2, got {})", parts.len())) }
    else { Err(format!("ValueError: too many values to unpack (expected 2, got {})", parts.len())) }
}

fn push_seq_pairs(items: &[Value], pairs: &mut Vec<(String, Value)>) -> Result<(), String> {
    if !items.is_empty() && !is_py_tuple(&items[0]) { return Err("TypeError: not a valid non-string sequence or mapping object".into()); }
    for item in items {
        let (key, value) = unpack_pair(item)?;
        pairs.push((py_str(&key), value));
    }
    Ok(())
}

fn encode_body(data: &Value, json_body: bool) -> Result<Value, String> {
    if json_body { return Ok(json!({"$bytes": py_json_dumps(data).into_bytes()})); }
    let mut pairs: Vec<(String, Value)> = Vec::new();
    match data {
        Value::Object(map) if map.len() == 1 && let Some(Value::Array(items)) = map.get("$dict") => {
            for item in items { if let Value::Array(pair) = item && pair.len() == 2 { pairs.push((py_str(&pair[0]), pair[1].clone())); } }
        }
        Value::Object(map) if map.len() == 1 && let Some(Value::Array(items)) = map.get("$tuple") => push_seq_pairs(items, &mut pairs)?,
        Value::Object(map) if map.len() == 1 && let Some(Value::Object(inner)) = map.get("$object") => {
            for (key, value) in inner { pairs.push((key.clone(), value.clone())); }
        }
        Value::Object(map) => for (key, value) in map { pairs.push((key.clone(), value.clone())); },
        Value::Array(items) => push_seq_pairs(items, &mut pairs)?,
        Value::String(text) if !text.is_empty() => return Err("TypeError: not a valid non-string sequence or mapping object".into()),
        _ => return Err("TypeError: not a valid non-string sequence or mapping object".into()),
    }
    let encoded = pairs.iter().map(|(key, value)| format!("{}={}", query_plus(key), query_plus(&py_str(value)))).collect::<Vec<_>>().join("&");
    Ok(json!({"$bytes": encoded.into_bytes()}))
}

pub(crate) struct HttpRequest { pub(crate) url: Value, pub(crate) prefix_api: bool, pub(crate) method: Value, pub(crate) headers: Vec<(String, Value)>, pub(crate) data: Option<Value>, pub(crate) timeout: Value, pub(crate) want_etag: bool }

pub(crate) enum HttpResult {
    Response { body: Value, etag: Value },
    HttpError { code: i64, reason: Value, body: Value },
    Raised { error: String, network: bool, text: Value },
}

fn http_open(request: &HttpRequest) -> HttpResult {
    #[cfg(feature = "python-module")]
    if let Some(result) = crate::offline::open_if_present(request) { return result; }
    native_http_open(request)
}

fn raised(error: String, network: bool, text: Value) -> HttpResult { HttpResult::Raised { error, network, text } }

fn request_body_bytes(data: &Value) -> Result<Vec<u8>, String> {
    let bytes_err = || format!("TypeError: a bytes-like object is required, not '{}'", type_name(data));
    match data {
        Value::String(text) => Ok(text.as_bytes().to_vec()),
        Value::Object(map) if map.len() == 1 => map.get("$bytes").and_then(Value::as_array).map(|items| items.iter().filter_map(Value::as_u64).map(|b| b as u8).collect()).ok_or_else(bytes_err),
        Value::Array(items) => Ok(items.iter().filter_map(Value::as_u64).map(|b| b as u8).collect()),
        _ => Err(bytes_err()),
    }
}

fn native_http_open(request: &HttpRequest) -> HttpResult {
    use std::time::Duration;
    let url = if request.prefix_api { format!("{API}{}", py_str(&request.url)) } else { py_str(&request.url) };
    let method = py_str(&request.method).to_ascii_uppercase();
    let body = match &request.data {
        None => Vec::new(),
        Some(value) => match request_body_bytes(value) { Ok(bytes) => bytes, Err(error) => return raised(error, false, Value::Null) },
    };
    let timeout = match num_of(&request.timeout) {
        Some(Num::Int(i)) => i as f64,
        Some(Num::Float(f)) => f,
        None => return raised("TypeError: timeout must be a number".into(), false, Value::Null),
    };
    if timeout <= 0.0 { return raised("ValueError: timeout value out of range".into(), false, Value::Null); }
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
    let config = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs_f64(timeout))).http_status_as_error(false).max_redirects(0).tls_config(tls).build();
    let agent: ureq::Agent = config.into();
    let mut builder = ureq::http::Request::builder().method(method.as_str()).uri(url.as_str());
    for (name, value) in &request.headers { builder = builder.header(name.as_str(), py_str(value)); }
    let built = match builder.body(body) { Ok(built) => built, Err(error) => return raised(format!("ValueError: {error}"), false, Value::Null) };
    let network_err = |error: String| { let text = format!("<urlopen error {error}>"); raised(format!("URLError: {text}"), true, Value::String(text)) };
    let mut response = match agent.run(built) { Ok(response) => response, Err(error) => return network_err(error.to_string()) };
    let status = response.status().as_u16();
    let reason = response.status().canonical_reason().unwrap_or("").to_string();
    let etag = if request.want_etag { response.headers().get("ETag").and_then(|v| v.to_str().ok()).map(|v| Value::String(v.into())).unwrap_or(Value::Null) } else { Value::Null };
    let bytes = match response.body_mut().read_to_vec() { Ok(bytes) => bytes, Err(error) => return network_err(error.to_string()) };
    let body = json!({"$bytes": bytes});
    if (200..300).contains(&status) { HttpResult::Response { body, etag } } else { HttpResult::HttpError { code: i64::from(status), reason: Value::String(reason), body } }
}

struct DecodeErr { value_error: bool, message: String }

fn json_constant_sentinel(text: &str) -> String {
    let mut sentinel = String::from("__zaku_json_const_");
    while text.contains(&sentinel) { sentinel.push('_'); }
    sentinel
}

fn replace_json_constants(text: &str, sentinel: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;
    while i < bytes.len() {
        if in_string {
            let ch = text[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            if escaped { escaped = false; }
            else if ch == '\\' { escaped = true; }
            else if ch == '"' { in_string = false; }
            continue;
        }
        let mut replaced = false;
        for token in ["-Infinity", "Infinity", "NaN"] {
            if text[i..].starts_with(token) {
                let before_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                let after_idx = i + token.len();
                let after_ok = after_idx >= bytes.len() || !(bytes[after_idx].is_ascii_alphanumeric() || bytes[after_idx] == b'_');
                if before_ok && after_ok {
                    out.push('"'); out.push_str(sentinel); out.push_str(token); out.push('"');
                    i = after_idx;
                    replaced = true;
                    break;
                }
            }
        }
        if replaced { continue; }
        let ch = text[i..].chars().next().unwrap_or('\0');
        if ch == '"' { in_string = true; escaped = false; }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn restore_json_constants(value: Value, sentinel: &str) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(|v| restore_json_constants(v, sentinel)).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, restore_json_constants(v, sentinel))).collect()),
        Value::Number(n) => {
            if n.is_f64() && n.as_f64().is_some_and(|x| x == 0.0 && x.is_sign_negative()) { json!({"$num": "-0"}) }
            else { Value::Number(n) }
        }
        Value::String(text) => {
            if let Some(marker) = text.strip_prefix(sentinel) && matches!(marker, "NaN" | "Infinity" | "-Infinity") {
                json!({"$num": marker})
            } else { Value::String(text) }
        }
        other => other,
    }
}

fn decode_json_body(body: &Value) -> Result<Value, DecodeErr> {
    let raw = match body {
        Value::Object(map) => map.get("$bytes").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(|b| b as u8).collect()).unwrap_or_default(),
        Value::String(text) => text.as_bytes().to_vec(),
        _ => Vec::new(),
    };
    let text = String::from_utf8(raw).map_err(|e| DecodeErr { value_error: true, message: format!("UnicodeDecodeError: {e}") })?;
    let text = if text.is_empty() { "{}" } else { text.as_str() };
    let sentinel = json_constant_sentinel(text);
    let prepared = replace_json_constants(text, &sentinel);
    serde_json::from_str(&prepared)
        .map(|value| restore_json_constants(value, &sentinel))
        .map_err(|e| DecodeErr { value_error: true, message: format!("json.decoder.JSONDecodeError: {e}") })
}

fn dict_view(value: &Value) -> Option<&Map<String, Value>> {
    let Value::Object(map) = value else { return None; };
    if map.len() == 1 && let Some(Value::Object(inner)) = map.get("$object") { return Some(inner); }
    Some(map)
}

fn py_get(payload: &Value, key: &str, default: &Value) -> Result<Value, String> {
    let Some(map) = dict_view(payload) else { return Err(format!("AttributeError: '{}' object has no attribute 'get'", type_name(payload))); };
    Ok(map.get(key).cloned().unwrap_or_else(|| default.clone()))
}

fn status_is_200(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.as_f64() == Some(200.0),
        Value::Object(map) if map.len() == 1 => map.get("$int").and_then(Value::as_str).is_some_and(|s| s.parse::<i128>().ok() == Some(200)),
        _ => false,
    }
}

fn finish_api(payload: Value) -> Result<Value, String> {
    let status = py_get(&payload, "status", &Value::Null)?;
    if !status_is_200(&status) {
        let msg = py_get(&payload, "msg", &Value::Null)?;
        return Err(fatal(&format!("{} {}", py_str(&status), py_str(&msg))));
    }
    py_get(&payload, "result", &Value::Null)
}

/// Port of `api` (`filesyard_upload.py:68`).
pub fn api(method: Value, path: Value, key: Value, data: Option<Value>, timeout: Value, json_body: Value) -> Result<Value, String> {
    let json_body = truthy(&json_body);
    let mut headers = vec![
        ("X-API-KEY".to_string(), key),
        ("Accept".to_string(), Value::String("application/json".into())),
        ("User-Agent".to_string(), Value::String("filesyard-upload/1.2".into())),
    ];
    let body = match &data {
        None => None,
        Some(value) => {
            let encoded = encode_body(value, json_body)?;
            headers.push(("Content-Type".to_string(), Value::String(if json_body { "application/json" } else { "application/x-www-form-urlencoded" }.into())));
            Some(encoded)
        }
    };
    let mut last: Option<String> = None;
    for attempt in 0..5 {
        let request = HttpRequest { url: path.clone(), prefix_api: true, method: method.clone(), headers: headers.clone(), data: body.clone(), timeout: timeout.clone(), want_etag: false };
        match http_open(&request) {
            HttpResult::Response { body: raw, .. } => return decode_json_body(&raw).map_err(|e| e.message).and_then(finish_api),
            HttpResult::HttpError { code, reason, body: raw } => {
                if (300..400).contains(&code) { return Err(fatal(&format!("the API answered with a redirect ({code}); not following it with your key"))); }
                let payload = match decode_json_body(&raw) {
                    Ok(payload) => payload,
                    Err(e) if e.value_error => Value::Object(Map::from_iter([("status".into(), json!(code)), ("msg".into(), reason.clone())])),
                    Err(e) => return Err(e.message),
                };
                if code == 429 || code >= 500 {
                    let msg = py_get(&payload, "msg", &Value::String(String::new()))?;
                    last = Some(format!("{code} {}", py_str(&msg)));
                    py_sleep(2f64.powi(attempt));
                    continue;
                }
                let status = py_get(&payload, "status", &json!(code))?;
                let msg = py_get(&payload, "msg", &reason)?;
                return Err(fatal(&format!("{} {}", py_str(&status), py_str(&msg))));
            }
            HttpResult::Raised { error, network, text } => {
                if network {
                    last = Some(format!("network: {}", py_str(&text)));
                    py_sleep(2f64.powi(attempt));
                    continue;
                }
                return Err(error);
            }
        }
    }
    Err(api_err(last.as_deref().unwrap_or("request failed")))
}

fn urlsplit_host(raw: &str) -> Result<(String, String), String> {
    let stripped: String = raw.trim_start_matches(|c: char| (c as u32) <= 0x20).chars().filter(|c| !matches!(c, '\t' | '\r' | '\n')).collect();
    let url = stripped.as_str();
    let bytes = url.as_bytes();
    let (scheme, rest) = match url.find(':') {
        Some(i) if i > 0 && bytes[0].is_ascii_alphabetic() && bytes[..i].iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) => (url[..i].to_ascii_lowercase(), &url[i + 1..]),
        _ => (String::new(), url),
    };
    if !rest.starts_with("//") { return Ok((scheme, String::new())); }
    let after = &rest[2..];
    let netloc = &after[..after.find(['/', '?', '#']).unwrap_or(after.len())];
    if netloc.contains('[') != netloc.contains(']') { return Err("ValueError: Invalid IPv6 URL".into()); }
    let host = if netloc.contains('[') {
        check_bracketed_netloc(netloc)?.to_lowercase()
    } else {
        let after_user = netloc.rsplit_once('@').map_or(netloc, |(_, host)| host);
        let host = match after_user.split_once('[') {
            Some((_, bracketed)) => bracketed.split_once(']').map_or(bracketed, |(host, _)| host),
            None => after_user.split_once(':').map_or(after_user, |(host, _)| host),
        };
        host.to_lowercase()
    };
    Ok((scheme, host))
}

fn check_bracketed_netloc(netloc: &str) -> Result<&str, String> {
    let after_user = netloc.rsplit_once('@').map_or(netloc, |(_, host)| host);
    let hostname = if let Some((before, bracketed)) = after_user.split_once('[') {
        if !before.is_empty() { return Err("ValueError: Invalid IPv6 URL".into()); }
        let (host, port) = bracketed.split_once(']').unwrap_or((bracketed, ""));
        if !port.is_empty() && !port.starts_with(':') { return Err("ValueError: Invalid IPv6 URL".into()); }
        host
    } else { after_user.split_once(':').map_or(after_user, |(host, _)| host) };
    check_bracketed_host(hostname)?;
    Ok(hostname)
}

fn check_bracketed_host(hostname: &str) -> Result<(), String> {
    if let Some(rest) = hostname.strip_prefix('v') {
        let (hex, after) = rest.split_once('.').unwrap_or(("", ""));
        if !hex.is_empty() && hex.bytes().all(|c| c.is_ascii_hexdigit()) && !after.is_empty() { return Ok(()); }
        return Err("ValueError: IPvFuture address is invalid".into());
    }
    let (address, zone) = hostname.split_once('%').map_or((hostname, None), |(address, zone)| (address, Some(zone)));
    if address.parse::<std::net::Ipv6Addr>().is_ok() && zone != Some("") { return Ok(()); }
    if address.parse::<std::net::Ipv4Addr>().is_ok() && zone.is_none() { return Err("ValueError: An IPv4 address cannot be in brackets".into()); }
    Err(format!("ValueError: '{hostname}' does not appear to be an IPv4 or IPv6 address"))
}

fn marker_str(map: &Map<String, Value>) -> Option<String> {
    if let Some(Value::Array(units)) = map.get("$utf16") {
        return Some(String::from_utf16_lossy(&units.iter().filter_map(Value::as_u64).map(|u| u as u16).collect::<Vec<u16>>()));
    }
    if let Some(Value::Array(points)) = map.get("$codepoints") {
        return Some(points.iter().filter_map(Value::as_u64).filter_map(|c| char::from_u32(c as u32)).collect());
    }
    None
}

fn unhashable_object(map: &Map<String, Value>) -> Option<&'static str> {
    if map.len() == 1 {
        if map.contains_key("$set") { return Some("set"); }
        if map.contains_key("$dict") || map.contains_key("$object") { return Some("dict"); }
        if let Some(Value::Array(items)) = map.get("$tuple") { return items.iter().find_map(unhashable_value); }
        if HASHABLE_MARKERS.iter().any(|key| map.contains_key(*key)) { return None; }
    }
    Some("dict")
}

fn unhashable_value(value: &Value) -> Option<&'static str> {
    match value { Value::Array(_) => Some("list"), Value::Object(map) => unhashable_object(map), _ => None }
}

fn non_str_error(value: &Value) -> String {
    if truthy(value) { format!("AttributeError: '{}' object has no attribute 'decode'", type_name(value)) }
    else { format!("TypeError: '{}' object is not subscriptable", type_name(value)) }
}

fn checked_bytes_url(map: &Map<String, Value>) -> Result<Value, String> {
    let bytes: Vec<u8> = map.get("$bytes").and_then(Value::as_array).map(|items| items.iter().filter_map(Value::as_u64).map(|b| b as u8).collect()).unwrap_or_default();
    if let Some(index) = bytes.iter().position(|b| !b.is_ascii()) {
        return Err(format!("UnicodeDecodeError: 'ascii' codec can't decode byte 0x{:02x} in position {index}: ordinal not in range(128)", bytes[index]));
    }
    let (_, host) = urlsplit_host(&String::from_utf8_lossy(&bytes))?;
    if !host.is_empty() { return Err("TypeError: a bytes-like object is required, not 'str'".into()); }
    let shown = py_bytes_repr(&bytes[..bytes.len().min(60)]);
    Err(fatal(&format!("refusing an upload link to an unexpected host: {shown}")))
}

/// Port of `checked_url` (`filesyard_upload.py:115`).
pub fn checked_url(url: Value) -> Result<Value, String> {
    let text = match &url {
        Value::String(text) => text.clone(),
        Value::Object(map) if has_kind(map, &["$bytes"]) => return checked_bytes_url(map),
        Value::Object(map) if map.len() == 1 => {
            if let Some(text) = marker_str(map) { text }
            else if let Some(Value::Array(items)) = map.get("$tuple") && items.is_empty() { return Err(fatal("refusing an upload link to an unexpected host: ()")); }
            else if let Some(kind) = unhashable_object(map) { return Err(format!("TypeError: unhashable type: '{kind}'")); }
            else { return Err(non_str_error(&url)); }
        }
        Value::Array(_) => return Err("TypeError: unhashable type: 'list'".into()),
        Value::Object(_) => return Err("TypeError: unhashable type: 'dict'".into()),
        other => return Err(non_str_error(other)),
    };
    let (scheme, host) = urlsplit_host(&text)?;
    let trusted = TRUSTED_HOSTS.contains(&host.as_str()) || TRUSTED_SUFFIXES.iter().any(|suffix| host.ends_with(suffix));
    if scheme != "https" || !trusted {
        let label = if host.is_empty() { text.chars().take(60).collect() } else { host };
        return Err(fatal(&format!("refusing an upload link to an unexpected host: {label}")));
    }
    Ok(url)
}

/// Port of `put_part` (`filesyard_upload.py:124`).
pub fn put_part(url: Value, data: Value, timeout: Value) -> Result<Value, String> {
    let request = HttpRequest {
        url, prefix_api: false, method: json!("PUT"),
        headers: vec![("Content-Type".to_string(), Value::String("application/octet-stream".into()))],
        data: Some(data), timeout, want_etag: true,
    };
    match http_open(&request) {
        HttpResult::Response { etag, .. } => if truthy(&etag) { Ok(etag) } else { Err(api_err("storage answered without an ETag")) },
        HttpResult::HttpError { code, .. } => {
            if (300..400).contains(&code) { Err(fatal(&format!("storage answered with a redirect ({code}); not following it"))) }
            else { Err(api_err(&format!("storage answered {code}"))) }
        }
        HttpResult::Raised { error, .. } => Err(error),
    }
}

/// Port of `md5_hex` (`filesyard_upload.py:139`).
pub fn md5_hex(etag: Value) -> Result<Value, String> {
    if !truthy(&etag) { return Ok(Value::Null); }
    match &etag {
        Value::String(text) => Ok(match md5_from_etag(text) { Some(hex) => Value::String(hex), None => Value::Null }),
        Value::Object(map) if map.len() == 1 && (map.contains_key("$utf16") || map.contains_key("$codepoints")) => Ok(Value::Null),
        other if marker_is_bytes(other) => Err("TypeError: cannot use a string pattern on a bytes-like object".into()),
        other => Err(format!("AttributeError: '{}' object has no attribute 'strip'", type_name(other))),
    }
}

fn marker_is_bytes(value: &Value) -> bool { matches!(value, Value::Object(map) if map.len() == 1 && map.contains_key("$bytes")) }
fn is_py_space(ch: char) -> bool { ch.is_whitespace() || matches!(ch, '\u{1c}'..='\u{1f}') }

fn md5_from_etag(text: &str) -> Option<String> {
    let trimmed = text.trim_matches(is_py_space);
    let bytes = trimmed.as_bytes();
    let mut i = usize::from(bytes.first() == Some(&b'"'));
    if i + 32 > bytes.len() { return None; }
    let hex = &trimmed[i..i + 32];
    if !hex.bytes().all(|c| c.is_ascii_hexdigit()) { return None; }
    i += 32;
    if bytes.get(i) == Some(&b'"') { i += 1; }
    if i != bytes.len() { return None; }
    Some(hex.to_ascii_lowercase())
}

/// Port of `human` (`filesyard_upload.py:145`).
pub fn human(n: Value) -> Result<Value, String> {
    match &n {
        Value::Bool(b) => Ok(json!(format!("{} B", if *b { "True" } else { "False" }))),
        Value::Number(num) if !num.is_f64() => {
            let i = num.as_i64().or_else(|| num.as_u64().map(|u| u as i64)).unwrap_or(0);
            if i < 1024 { Ok(json!(format!("{i} B"))) } else { human_float(i as f64) }
        }
        Value::Number(num) => human_float(num.as_f64().unwrap_or(f64::NAN)),
        Value::Object(map) if map.len() == 1 => {
            if let Some(s) = map.get("$num").and_then(Value::as_str) {
                let x = match s { "Infinity" => f64::INFINITY, "-Infinity" => f64::NEG_INFINITY, "-0" => -0.0, _ => f64::NAN };
                return human_float(x);
            }
            if let Some(s) = map.get("$float").and_then(Value::as_str) { return human_float(s.parse::<f64>().unwrap_or(f64::NAN)); }
            if let Some(s) = map.get("$int").and_then(Value::as_str) {
                if let Ok(i) = s.parse::<i64>() { return if i < 1024 { Ok(json!(format!("{i} B"))) } else { human_float(i as f64) }; }
                if let Ok(x) = s.parse::<f64>() { return human_float(x); }
                return Err("OverflowError: int too large to convert to float".into());
            }
            Err(type_error("<", &n, "int"))
        }
        Value::String(_) | Value::Null | Value::Array(_) | Value::Object(_) => Err(type_error("<", &n, "int")),
    }
}

fn type_error(op: &str, left: &Value, right: &str) -> String {
    format!("TypeError: '{op}' not supported between instances of '{}' and '{right}'", type_name(left))
}

fn human_float(x: f64) -> Result<Value, String> {
    let mut current = x;
    for (index, unit) in ["B", "KB", "MB", "GB", "TB"].iter().enumerate() {
        if current < 1024.0 || *unit == "TB" {
            if index == 0 { return Ok(json!(format!("{} B", py_format_float(current, "str")))); }
            return Ok(json!(format!("{} {}", py_format_float(current, ".1f"), unit)));
        }
        current /= 1024.0;
    }
    Ok(json!(format!("{} B", py_format_float(current, "str"))))
}

fn py_float_str(x: f64) -> String {
    if x.is_nan() { return "nan".into(); }
    if x.is_infinite() { return if x > 0.0 { "inf".into() } else { "-inf".into() }; }
    if x == 0.0 { return if x.is_sign_negative() { "-0.0".into() } else { "0.0".into() }; }
    let abs = x.abs();
    if abs < 1e-4 || abs >= 1e16 {
        let raw = format!("{x:?}");
        if let Some((mantissa, exp)) = raw.split_once(['e', 'E']) {
            let (sign, digits) = if let Some(rest) = exp.strip_prefix('-') { ('-', rest) }
                else if let Some(rest) = exp.strip_prefix('+') { ('+', rest) } else { ('+', exp) };
            let padded = if digits.len() == 1 { format!("0{digits}") } else { digits.to_string() };
            return format!("{mantissa}e{sign}{padded}");
        }
    }
    let raw = format!("{x}");
    if raw.contains('.') || raw.contains('e') || raw.contains('E') { raw } else { format!("{raw}.0") }
}

fn py_format_float(x: f64, spec: &str) -> String {
    if spec == "str" { py_float_str(x) }
    else if x.is_nan() { "nan".into() }
    else if x.is_infinite() { if x > 0.0 { "inf".into() } else { "-inf".into() } }
    else { format!("{x:.1}") }
}

#[derive(Clone, Copy)]
enum Num { Int(i128), Float(f64) }

fn num_of(value: &Value) -> Option<Num> {
    match value {
        Value::Bool(b) => Some(Num::Int(i128::from(*b))),
        Value::Number(n) => {
            if n.is_f64() { n.as_f64().map(Num::Float) }
            else if let Some(i) = n.as_i64() { Some(Num::Int(i128::from(i))) }
            else { n.as_u64().map(|u| Num::Int(i128::from(u))).or_else(|| n.as_f64().map(Num::Float)) }
        }
        Value::Object(map) if map.len() == 1 => {
            if let Some(s) = map.get("$int").and_then(Value::as_str) { s.parse::<i128>().ok().map(Num::Int).or_else(|| s.parse::<f64>().ok().map(Num::Float)) }
            else if let Some(s) = map.get("$float").and_then(Value::as_str) { s.parse::<f64>().ok().map(Num::Float) }
            else { map.get("$num").and_then(Value::as_str).map(|s| Num::Float(match s { "Infinity" => f64::INFINITY, "-Infinity" => f64::NEG_INFINITY, "-0" => -0.0, _ => f64::NAN })) }
        }
        _ => None,
    }
}

fn both_nums<R>(a: Num, b: Num, int: impl FnOnce(i128, i128) -> R, mixed: impl FnOnce(i128, f64) -> R, rev: impl FnOnce(f64, i128) -> R, flt: impl FnOnce(f64, f64) -> R) -> R {
    match (a, b) { (Num::Int(x), Num::Int(y)) => int(x, y), (Num::Int(x), Num::Float(y)) => mixed(x, y), (Num::Float(x), Num::Int(y)) => rev(x, y), (Num::Float(x), Num::Float(y)) => flt(x, y) }
}

fn sub(a: Num, b: Num) -> Num {
    both_nums(a, b,
        |x, y| x.checked_sub(y).map_or(Num::Float(x as f64 - y as f64), Num::Int),
        |x, y| Num::Float(x as f64 - y),
        |x, y| Num::Float(x - y as f64),
        |x, y| Num::Float(x - y))
}

fn mul(a: Num, b: Num) -> Num {
    both_nums(a, b,
        |x, y| x.checked_mul(y).map_or(Num::Float(x as f64 * y as f64), Num::Int),
        |x, y| Num::Float(x as f64 * y),
        |x, y| Num::Float(x * y as f64),
        |x, y| Num::Float(x * y))
}

fn lt(a: Num, b: Num) -> bool { both_nums(a, b, |x, y| x < y, |x, y| (x as f64) < y, |x, y| x < y as f64, |x, y| x < y) }

fn cmp_nums(a: Num, b: Num) -> std::cmp::Ordering {
    both_nums(a, b, |x, y| x.cmp(&y),
        |x, y| (x as f64).partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
        |x, y| x.partial_cmp(&(y as f64)).unwrap_or(std::cmp::Ordering::Equal),
        |x, y| x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal))
}

fn part_position(n: &Value, part_size: &Value) -> Result<Num, String> {
    let Some(number) = num_of(n) else { return Err(format!("TypeError: unsupported operand type(s) for -: '{}' and 'int'", type_name(n))); };
    let minus = sub(number, Num::Int(1));
    let Some(size) = num_of(part_size) else { return Err(format!("TypeError: can't multiply sequence by non-int of type '{}'", type_name(part_size))); };
    Ok(mul(minus, size))
}

fn part_read_count(part_size: &Value, size: &Value, position: Num) -> Result<i128, String> {
    let Some(block) = num_of(part_size) else { return Err("TypeError: argument should be integer or None, not 'float'".into()); };
    let Some(total) = num_of(size) else { return Err(format!("TypeError: unsupported operand type(s) for -: '{}' and '{}'", type_name(size), type_name(part_size))); };
    let remaining = sub(total, position);
    match if lt(remaining, block) { remaining } else { block } { Num::Int(i) => Ok(i), Num::Float(_) => Err("TypeError: argument should be integer or None, not 'float'".into()) }
}

enum PathSpec { Text(String), Bytes(Vec<u8>) }

fn path_spec(path: &Value) -> Result<PathSpec, String> {
    let bytes_of = |items: &[Value]| PathSpec::Bytes(items.iter().filter_map(Value::as_u64).map(|b| b as u8).collect());
    match path {
        Value::String(text) => Ok(PathSpec::Text(text.clone())),
        Value::Object(map) => {
            if let Some(inner) = map.get("$path") {
                match inner {
                    Value::String(text) => Ok(PathSpec::Text(text.clone())),
                    Value::Object(bytes) => Ok(match bytes.get("$bytes").and_then(Value::as_array) { Some(arr) => bytes_of(arr), None => PathSpec::Text(py_str(inner)) }),
                    _ => Ok(PathSpec::Text(py_str(inner))),
                }
            } else if let Some(arr) = map.get("$bytes").and_then(Value::as_array) {
                Ok(bytes_of(arr))
            } else {
                Err(format!("TypeError: expected str, bytes or os.PathLike object, not {}", type_name(path)))
            }
        }
        other => Err(format!("TypeError: expected str, bytes or os.PathLike object, not {}", type_name(other))),
    }
}

fn io_fail(err: &std::io::Error, display: &str) -> String {
    use std::io::ErrorKind;
    if err.kind() == ErrorKind::InvalidInput { return "ValueError: embedded null character".into(); }
    let code = err.raw_os_error().unwrap_or(0);
    if err.kind() == ErrorKind::NotFound || code == 2 || code == 3 { return format!("FileNotFoundError: [Errno 2] No such file or directory: '{display}'"); }
    if err.kind() == ErrorKind::PermissionDenied || code == 5 || code == 13 { return format!("PermissionError: [Errno 13] Permission denied: '{display}'"); }
    if code == 267 || code == 20 { return format!("NotADirectoryError: [WinError {code}] The directory name is invalid: '{display}'"); }
    if code == 21 { return format!("IsADirectoryError: [Errno 21] Is a directory: '{display}'"); }
    format!("OSError: {err}")
}

fn open_path(spec: &PathSpec, display: &str) -> Result<std::fs::File, String> {
    let raw = match spec { PathSpec::Text(text) => text.as_bytes(), PathSpec::Bytes(bytes) => bytes.as_slice() };
    if raw.contains(&0) { return Err("ValueError: embedded null character".into()); }
    let path: std::borrow::Cow<'_, str> = match spec {
        PathSpec::Text(text) => std::borrow::Cow::Borrowed(text),
        PathSpec::Bytes(bytes) => std::borrow::Cow::Owned(String::from_utf8_lossy(bytes).into_owned()),
    };
    let file = std::fs::File::open(path.as_ref()).map_err(|e| io_fail(&e, display))?;
    if file.metadata().map(|m| m.is_dir()).unwrap_or(false) { return Err(format!("PermissionError: [Errno 13] Permission denied: '{display}'")); }
    Ok(file)
}

fn read_count(file: &mut std::fs::File, count: i128) -> Result<Vec<u8>, String> {
    if count < -1 { return Err("ValueError: read length must be non-negative or -1".into()); }
    let mut buffer = Vec::new();
    if count == -1 { file.read_to_end(&mut buffer).map_err(|e| io_fail(&e, ""))?; }
    else if let Ok(limit) = u64::try_from(count) && limit > 0 { (&*file).take(limit).read_to_end(&mut buffer).map_err(|e| io_fail(&e, ""))?; }
    Ok(buffer)
}

fn check_parts(keys: Vec<Value>, fetch: &mut dyn FnMut(&Value) -> Result<Value, String>, file: &mut std::fs::File, part_size: &Value, size: &Value, total: usize, stdout: &mut String) -> Result<(), String> {
    for (index, n) in keys.into_iter().enumerate() {
        let etag = fetch(&n)?;
        let want = match md5_hex(etag)? {
            Value::String(hex) => hex,
            _ => return Err(fatal(&format!("part {}: the stored fingerprint cannot be checked; start a new upload instead", py_str(&n)))),
        };
        let position = part_position(&n, part_size)?;
        let offset = match position { Num::Int(i) => i, Num::Float(_) => return Err("TypeError: 'float' object cannot be interpreted as an integer".into()) };
        if offset < 0 { return Err("OSError: [Errno 22] Invalid argument".into()); }
        let offset = u64::try_from(offset).map_err(|_| "OverflowError: Python int too large to convert to C ssize_t".to_string())?;
        file.seek(SeekFrom::Start(offset)).map_err(|e| io_fail(&e, ""))?;
        let data = read_count(file, part_read_count(part_size, size, position)?)?;
        if md5_hexdigest(&data) != want {
            let part = py_str(&n);
            return Err(fatal(&format!("part {part} already stored is NOT the same as this file's part {part}. This is not the file the upload was started with; resuming would mix two files. Start a new upload instead.")));
        }
        stdout.push_str(&format!("\r  {}/{} checked", index + 1, total));
    }
    stdout.push_str("\r  all stored parts match this file.          \n");
    Ok(())
}

/// Port of `verify_stored_parts` (`filesyard_upload.py:152`).
///
/// The original prints: write what it prints to `stdout`, which the caller then prints.
fn done_items(done: &Value) -> Option<&[Value]> {
    if let Value::Object(map) = done && map.len() == 1 {
        if let Some(Value::Array(items)) = map.get("$dict") { return Some(items); }
        if let Some(Value::Array(items)) = map.get("$bytes") { return Some(items); }
    }
    None
}

fn done_len(done: &Value) -> Result<usize, String> {
    if let Some(items) = done_items(done) {
        if matches!(done, Value::Object(m) if m.contains_key("$dict")) { return Ok(items.len()); }
        return Ok(items.len());
    }
    match done {
        Value::Object(map) => Ok(map.len()),
        Value::Array(items) => Ok(items.len()),
        Value::String(text) => Ok(text.chars().count()),
        other => Err(format!("TypeError: object of type '{}' has no len()", type_name(other))),
    }
}

fn sort_done_keys(keys: &mut [Value]) -> Result<(), String> {
    let mut error: Option<String> = None;
    keys.sort_by(|a, b| {
        if error.is_some() { return std::cmp::Ordering::Equal; }
        match (num_of(a), num_of(b)) {
            (Some(x), Some(y)) => cmp_nums(x, y),
            (None, None) => match (a, b) {
                (Value::String(x), Value::String(y)) => x.cmp(y),
                _ => {
                    error = Some(format!("TypeError: '<' not supported between instances of '{}' and '{}'", type_name(a), type_name(b)));
                    std::cmp::Ordering::Equal
                }
            },
            _ => {
                if let Value::String(x) = a && let Value::String(y) = b { return x.cmp(y); }
                let (first, second) = match (a, b) {
                    (Value::String(_), _) => (b, a),
                    _ => (a, b),
                };
                error = Some(format!("TypeError: '<' not supported between instances of '{}' and '{}'", type_name(second), type_name(first)));
                std::cmp::Ordering::Equal
            }
        }
    });
    if let Some(error) = error { Err(error) } else { Ok(()) }
}

pub fn verify_stored_parts(path: Value, done: Value, part_size: Value, size: Value, stdout: &mut String) -> Result<(), String> {
    let total = done_len(&done)?;
    let spec = path_spec(&path)?;
    let base = match &spec {
        PathSpec::Text(text) => std::path::Path::new(text).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| text.clone()),
        PathSpec::Bytes(bytes) => {
            let trimmed = if bytes.ends_with(b"/") || bytes.ends_with(b"\\") { &bytes[..bytes.len() - 1] } else { bytes.as_slice() };
            let name = match trimmed.iter().rposition(|&b| b == b'/' || b == b'\\') { Some(i) => &trimmed[i + 1..], None => trimmed };
            py_bytes_repr(name)
        }
    };
    stdout.push_str(&format!("Checking the {total} stored parts against {base}...\n"));
    let mut file = open_path(&spec, &base)?;
    let mut keys: Vec<Value> = if let Some(items) = done_items(&done) {
        if matches!(&done, Value::Object(m) if m.contains_key("$dict")) {
            items.iter().filter_map(|pair| match pair { Value::Array(pair) => pair.first().cloned(), _ => None }).collect()
        } else { items.to_vec() }
    } else {
        match &done {
            Value::Object(map) => map.keys().map(|k| Value::String(k.clone())).collect(),
            Value::Array(items) => items.clone(),
            Value::String(text) => text.chars().map(|c| Value::String(c.to_string())).collect(),
            other => return Err(format!("TypeError: '{}' object is not iterable", type_name(other))),
        }
    };
    sort_done_keys(&mut keys)?;
    let mut fetch = |n: &Value| -> Result<Value, String> {
        if let Some(items) = done_items(&done) {
            if matches!(&done, Value::Object(m) if m.contains_key("$dict")) {
                for pair in items {
                    if let Value::Array(pair) = pair && pair.len() == 2 && pair[0] == *n { return Ok(pair[1].clone()); }
                }
                return Err(format!("KeyError: {}", py_str(n)));
            }
            let index = match n {
                Value::Number(num) if num.is_f64() => return Err("TypeError: bytes indices must be integers or slices, not float".into()),
                Value::Number(num) => num.as_i64().map(i128::from).or_else(|| num.as_u64().map(i128::from)).ok_or("IndexError: index out of range")?,
                Value::Bool(b) => i128::from(*b),
                other => return Err(format!("TypeError: bytes indices must be integers or slices, not {}", type_name(other))),
            };
            let len = items.len() as i128;
            let real = if index < 0 { index + len } else { index };
            if real < 0 || real >= len { return Err("IndexError: index out of range".into()); }
            return Ok(items[real as usize].clone());
        }
        match &done {
            Value::Object(map) => map.get(&py_str(n)).cloned().ok_or_else(|| format!("KeyError: {}", py_str(n))),
            Value::Array(items) => {
                let index = match n {
                    Value::Number(num) if num.is_f64() => return Err("TypeError: list indices must be integers or slices, not float".into()),
                    Value::Number(num) => num.as_i64().map(i128::from).or_else(|| num.as_u64().map(i128::from)).ok_or("IndexError: list index out of range")?,
                    Value::Bool(b) => i128::from(*b),
                    other => return Err(format!("TypeError: list indices must be integers or slices, not {}", type_name(other))),
                };
                let len = items.len() as i128;
                let real = if index < 0 { index + len } else { index };
                if real < 0 || real >= len { return Err("IndexError: list index out of range".into()); }
                Ok(items[real as usize].clone())
            }
            Value::String(_) => Err(format!("TypeError: string indices must be integers, not '{}'", type_name(n))),
            _ => Err(format!("KeyError: {}", py_str(n))),
        }
    };
    check_parts(keys, &mut fetch, &mut file, &part_size, &size, total, stdout)
}

fn md5_hexdigest(data: &[u8]) -> String { format!("{:x}", Md5::digest(data)) }
}

pub(crate) use inner::{API, HttpRequest, HttpResult};
pub use inner::{api, checked_url, human, md5_hex, put_part, verify_stored_parts};
