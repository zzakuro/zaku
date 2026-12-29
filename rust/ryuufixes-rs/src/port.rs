//! The Rust port of `ryuufixes.py`.
//!
//! The catalogue parsing and the URL/credential rules are native Rust: no
//! Python calls are made.

#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};
use std::sync::OnceLock;

const CATALOGUE: &str = "https://generator.ryuu.lol/files/fixes.json";
const BASE: &str = "https://generator.ryuu.lol";
pub const USER_AGENT: &str = "zaku/1 (+https://localhost)";
pub const KEY_HEADER: &str = "X-Auth-Key";
const REQUEST_PATHS: [(&str, &str); 3] = [
    ("update", "/requestupdate"),
    ("game", "/request"),
    ("branch", "/requestbranch"),
];
const TIMEOUT: i64 = 60;
const UNAUTHORIZED: &str = "Login, auth_key, or auth_code required.";
const ZIP_MAGIC: [u8; 4] = [b'P', b'K', 3, 4];
const PROBE_APPID: &str = "1";
const CHECK_TIMEOUT: i64 = 25;

#[derive(Clone, Debug, Default)]
pub struct HttpResponse {
    pub status: i64,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

pub type HttpFetcher =
    Box<dyn Fn(&str, &[(String, String)], i64) -> Result<HttpResponse, String> + Send + Sync>;

static HTTP: OnceLock<HttpFetcher> = OnceLock::new();

/// Replace the HTTP transport for this process (tests use a fake).
pub fn set_http(fetcher: HttpFetcher) {
    let _ = HTTP.set(fetcher);
}

fn default_http(
    url: &str,
    headers: &[(String, String)],
    timeout: i64,
) -> Result<HttpResponse, String> {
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
    let mut builder = ureq::http::Request::builder()
        .method(ureq::http::Method::GET)
        .uri(url);
    for (name, value) in headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let built = builder
        .body(Vec::new())
        .map_err(|error| format!("ValueError: {error}"))?;
    let mut response = agent.run(built).map_err(|error| match error {
        ureq::Error::Timeout(_) => "timed out".to_string(),
        other => other.to_string(),
    })?;
    let status = i64::from(response.status().as_u16());
    let out_headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    let body = response
        .body_mut()
        .read_to_vec()
        .map_err(|error| error.to_string())?;
    Ok(HttpResponse {
        status,
        body,
        headers: out_headers,
    })
}

fn http_get(url: &str, headers: &[(String, String)], timeout: i64) -> Result<HttpResponse, String> {
    if let Some(fetcher) = HTTP.get() {
        fetcher(url, headers, timeout)
    } else {
        default_http(url, headers, timeout)
    }
}

fn is_py_space(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '\u{1c}'..='\u{1f}')
}

fn py_strip(text: &str) -> String {
    text.trim_matches(is_py_space).to_string()
}

fn type_name(v: &Value) -> String {
    match v {
        Value::Null => "NoneType".into(),
        Value::Bool(_) => "bool".into(),
        Value::Number(n) => {
            if n.is_f64() {
                "float".into()
            } else {
                "int".into()
            }
        }
        Value::String(_) => "str".into(),
        Value::Array(_) => "list".into(),
        Value::Object(map) => {
            if map.len() == 1 {
                let key = map.keys().next().map(String::as_str).unwrap_or("");
                match key {
                    "$bytes" => return "bytes".into(),
                    "$tuple" => return "tuple".into(),
                    "$set" => return "set".into(),
                    "$dict" => return "dict".into(),
                    "$path" => return "WindowsPath".into(),
                    "$int" => return "int".into(),
                    "$float" | "$num" => return "float".into(),
                    "$utf16" | "$codepoints" => return "str".into(),
                    _ => {}
                }
            }
            if map.len() == 2
                && let (Some(Value::String(class)), Some(Value::Object(_))) =
                    (map.get("$object"), map.get("attrs"))
            {
                return class.clone();
            }
            "dict".into()
        }
    }
}

fn is_py_dict(v: &Value) -> bool {
    match v {
        Value::Object(map) => {
            if map.len() == 1 {
                if let Some(inner) = map.get("$object") {
                    return inner.is_object();
                }
                if map.keys().next().is_some_and(|k| k.starts_with('$')) {
                    return false;
                }
            }
            !(map.len() == 2 && map.contains_key("$object") && map.contains_key("attrs"))
        }
        _ => false,
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|x| x != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => {
            if m.len() == 1
                && let Some((k, inner)) = m.iter().next()
            {
                match (k.as_str(), inner) {
                    ("$bytes", Value::Array(a))
                    | ("$tuple", Value::Array(a))
                    | ("$set", Value::Array(a))
                    | ("$dict", Value::Array(a)) => return !a.is_empty(),
                    ("$int", Value::String(s)) => {
                        return s.trim_start_matches(['+', '-']).chars().any(|c| c != '0');
                    }
                    ("$float", Value::String(s)) => {
                        return s.parse::<f64>().map(|x| x != 0.0).unwrap_or(true);
                    }
                    ("$num", Value::String(s)) => {
                        return matches!(s.as_str(), "NaN" | "Infinity" | "-Infinity");
                    }
                    ("$object", Value::Object(inner)) => return !inner.is_empty(),
                    _ => {}
                }
            }
            !m.is_empty()
        }
    }
}

fn text_field(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => py_strip(s),
        _ => String::new(),
    }
}

/// `entry.get(key)` on a Python dict carried as JSON.
fn dict_lookup<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    let map = v.as_object()?;
    if map.len() == 1 {
        if let Some(Value::Object(inner)) = map.get("$object") {
            return inner.get(key);
        }
        if map.keys().next().is_some_and(|k| k.starts_with('$')) {
            return None;
        }
    }
    if map.len() == 2 && map.contains_key("$object") && map.contains_key("attrs") {
        return None;
    }
    map.get(key)
}

fn parse_fixes(raw: &[Value], appid: &str) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for (index, item) in raw.iter().enumerate() {
        if !is_py_dict(item) {
            return Err(format!(
                "ryuufixes.Unreachable: {CATALOGUE} app {appid} fix {index} is not an object (it is {}). The schema has probably changed. Nothing has been written.",
                type_name(item)
            ));
        }
        let href = text_field(dict_lookup(item, "href"));
        let filename = text_field(dict_lookup(item, "filename"));
        if href.is_empty() || filename.is_empty() {
            let href_repr = py_repr_text(&href);
            let filename_repr = py_repr_text(&filename);
            return Err(format!(
                "ryuufixes.Unreachable: {CATALOGUE} app {appid} fix {index} has no href or no filename (href={href_repr}, filename={filename_repr}). The schema has probably changed. Nothing has been written."
            ));
        }
        let note = dict_lookup(item, "extra_steps");
        let steps = text_field(note);
        let has_note = match note {
            Some(Value::String(_)) => !steps.is_empty(),
            Some(other) => truthy(other),
            None => false,
        };
        let bad_iterable = || {
            let kind = match dict_lookup(item, "badges") {
                Some(other) => type_name(other),
                None => "NoneType".to_string(),
            };
            format!("TypeError: '{kind}' object is not iterable")
        };
        let iter_values: Vec<Value> = match dict_lookup(item, "badges") {
            None => Vec::new(),
            Some(v) if !truthy(v) => Vec::new(),
            Some(Value::String(s)) => s.chars().map(|c| Value::String(c.to_string())).collect(),
            Some(Value::Array(a)) => a.clone(),
            Some(Value::Object(m)) if m.len() == 1 => {
                let Some((k, inner)) = m.iter().next() else {
                    return Err(bad_iterable());
                };
                match (k.as_str(), inner) {
                    ("$tuple", Value::Array(a))
                    | ("$set", Value::Array(a))
                    | ("$bytes", Value::Array(a))
                    | ("$dict", Value::Array(a)) => a.clone(),
                    ("$object", Value::Object(inner)) => {
                        inner.keys().map(|k| Value::String(k.clone())).collect()
                    }
                    (key, _) if key.starts_with('$') => return Err(bad_iterable()),
                    _ => m.keys().map(|k| Value::String(k.clone())).collect(),
                }
            }
            Some(Value::Object(m))
                if m.len() == 2
                    && ((m.contains_key("$object") && m.contains_key("attrs"))
                        || (m.contains_key("$repr") && m.contains_key("text"))) =>
            {
                return Err(bad_iterable());
            }
            Some(Value::Object(m)) => m.keys().map(|k| Value::String(k.clone())).collect(),
            Some(_) => return Err(bad_iterable()),
        };
        let badges: Vec<Value> = iter_values
            .iter()
            .map(|b| text_field(Some(b)))
            .filter(|s| !s.is_empty())
            .map(Value::String)
            .collect();
        let fix = json!({
            "appid": appid,
            "name": "",
            "url": href,
            "filename": filename,
            "size_text": text_field(dict_lookup(item, "size")),
            "badges": badges,
            "steps": steps,
            "extra_steps": has_note,
        });
        out.push(json!({"$object": "RyuuFix", "attrs": fix}));
    }
    Ok(out)
}

fn py_repr_text(text: &str) -> String {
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
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Port of `parse_catalogue` (`ryuufixes.py:202`).
pub fn parse_catalogue(payload: Value) -> Result<Vec<Value>, String> {
    let Value::Array(entries) = payload else {
        return Err(format!(
            "ryuufixes.Unreachable: {CATALOGUE} did not return a JSON array (it returned {}). Refusing rather than reporting an empty catalogue. Nothing has been written.",
            type_name(&payload)
        ));
    };
    if entries.is_empty() {
        return Err(format!(
            "ryuufixes.Unreachable: {CATALOGUE} returned an empty array. It listed 512 games with a fix when this was measured on 2026-10-23, so an empty answer is far more likely to be a broken response than a service that has withdrawn every fix. Refusing rather than reporting an empty catalogue. Nothing has been written."
        ));
    }
    let mut games = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if !is_py_dict(entry) {
            return Err(format!(
                "ryuufixes.Unreachable: {CATALOGUE} entry {index} is not an object (it is {}). The schema has probably changed. Nothing has been written.",
                type_name(entry)
            ));
        }
        let appid = text_field(dict_lookup(entry, "appid"));
        let raw_fixes = dict_lookup(entry, "fixes");
        let fixes = match (appid.is_empty(), raw_fixes.and_then(Value::as_array)) {
            (false, Some(list)) => parse_fixes(list, &appid)?,
            _ => {
                let fixes_name = raw_fixes
                    .map(type_name)
                    .unwrap_or_else(|| "NoneType".into());
                let appid_repr = py_repr_text(&appid);
                return Err(format!(
                    "ryuufixes.Unreachable: {CATALOGUE} entry {index} has no appid or no fixes list (appid={appid_repr}, fixes={fixes_name}). The schema has probably changed. Nothing has been written."
                ));
            }
        };
        let game = json!({
            "appid": appid,
            "name": text_field(dict_lookup(entry, "name")),
            "fixes": fixes,
        });
        games.push(json!({"$object": "RyuuGame", "attrs": game}));
    }
    Ok(games)
}

// ------------------------------------------------------------------ network

fn unreachable(message: impl Into<String>) -> String {
    format!("ryuufixes.Unreachable: {}", message.into())
}

fn unauthenticated(message: impl Into<String>) -> String {
    format!("ryuufixes.Unauthenticated: {}", message.into())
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

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        let ch = *byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn bytes_repr(bytes: &[u8]) -> String {
    let mut out = String::from("b'");
    for &byte in bytes {
        match byte {
            b'\\' => out.push_str("\\\\"),
            b'\'' => out.push_str("\\'"),
            0x20..=0x7e => out.push(byte as char),
            other => out.push_str(&format!("\\x{other:02x}")),
        }
    }
    out.push('\'');
    out
}

/// Port of `_get` (`ryuufixes.py:365`). `(status, body, headers)` or `Unreachable`.
#[allow(clippy::type_complexity)]
pub fn get(
    url: &str,
    headers: Option<&[(String, String)]>,
    timeout: i64,
) -> Result<(i64, Vec<u8>, Vec<(String, String)>), String> {
    let mut all = vec![("User-Agent".to_string(), USER_AGENT.to_string())];
    if let Some(extra) = headers {
        all.extend(extra.iter().cloned());
    }
    match http_get(url, &all, timeout) {
        Ok(response) => {
            let status = response.status;
            let body = response.body;
            let headers = response.headers;
            if status == 401 {
                return Err(unauthenticated(format!(
                    "Ryuu refused the request ({status}): {UNAUTHORIZED}"
                )));
            }
            if status == 404 {
                return Err(unreachable(format!("{url} -> HTTP 404 (not there)")));
            }
            if status >= 400 {
                let head = String::from_utf8_lossy(&body[..body.len().min(160)]).into_owned();
                return Err(unreachable(format!("{url} -> HTTP {status} {head}")));
            }
            Ok((status, body, headers))
        }
        Err(error) => Err(unreachable(format!("{url} -> {error}"))),
    }
}

/// Port of `listings` (`ryuufixes.py:405`).
pub fn listings(cookie: &str) -> Result<Vec<Value>, String> {
    let _ = cookie;
    let (_status, body, _headers) = get(CATALOGUE, None, TIMEOUT)?;
    let text = match String::from_utf8(body.clone()) {
        Ok(text) => text,
        Err(error) => {
            let head = String::from_utf8_lossy(&body[..body.len().min(120)]).into_owned();
            return Err(unreachable(format!(
                "{CATALOGUE} did not come back as JSON ({error}): {head}. Refusing rather than reporting an empty catalogue. Nothing has been written."
            )));
        }
    };
    let payload: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(error) => {
            let head = String::from_utf8_lossy(&body[..body.len().min(120)]).into_owned();
            return Err(unreachable(format!(
                "{CATALOGUE} did not come back as JSON ({error}): {head}. Refusing rather than reporting an empty catalogue. Nothing has been written."
            )));
        }
    };
    parse_catalogue(payload)
}

/// Port of `for_appid` (`ryuufixes.py:425`).
pub fn for_appid(appid: &str, cookie: &str) -> Result<Value, String> {
    let wanted = appid.trim();
    let games = listings(cookie)?;
    for game in &games {
        if marker_attrs(game, "RyuuGame")
            .map(|attrs| attrs.get("appid").and_then(Value::as_str).unwrap_or(""))
            == Some(wanted)
        {
            return Ok(game.clone());
        }
    }
    Err(unreachable(format!(
        "Ryuu's catalogue has no game with app id {wanted}; it lists {} game(s) with a fix. That is the answer 'not on Ryuu', not a failure.",
        games.len()
    )))
}

/// Port of `_credential_headers` (`ryuufixes.py:458`).
pub fn credential_headers(cookie: &str, key: &str) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    if !cookie.trim().is_empty() {
        headers.push(("Cookie".to_string(), format!("session={}", cookie.trim())));
    }
    if !key.trim().is_empty() {
        headers.push((KEY_HEADER.to_string(), key.trim().to_string()));
    }
    headers
}

fn json_error_text(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body).into_owned();
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => match map.get("error") {
            Some(Value::Null) | None => String::new(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
        },
        _ => String::new(),
    }
}

/// Port of `check` (`ryuufixes.py:493`). Never sends the value back.
pub fn check(cookie: &str, key: &str) -> Result<Value, String> {
    if cookie.trim().is_empty() && key.trim().is_empty() {
        return Ok(json!({"ok": false,
            "detail": "no Ryuu credential is stored, so there is nothing to ask"}));
    }
    let url = format!("{BASE}/api/download/{PROBE_APPID}");
    let mut headers = vec![("User-Agent".to_string(), USER_AGENT.to_string())];
    headers.extend(credential_headers(cookie, key));
    let response = match http_get(&url, &headers, CHECK_TIMEOUT) {
        Ok(response) => response,
        Err(error) => {
            return Ok(json!({"ok": false, "detail": format!("could not reach {BASE}: {error}")}));
        }
    };
    let status = response.status;
    let body = if (200..300).contains(&status) {
        response.body[..response.body.len().min(65536)].to_vec()
    } else {
        response.body[..response.body.len().min(4096)].to_vec()
    };
    let said = json_error_text(&body);
    if status == 200 || status == 404 {
        let suffix = if said.is_empty() {
            String::new()
        } else {
            format!(": {said}")
        };
        return Ok(json!({"ok": true,
            "detail": format!("the archive gate opened (HTTP {status}{suffix})")}));
    }
    let suffix = if said.is_empty() {
        String::new()
    } else {
        format!(" {said}")
    };
    Ok(json!({"ok": false,
        "detail": format!("refused: HTTP {status}{suffix}")}))
}

fn refusal_said(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body).into_owned();
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text)
        && let Some(Value::String(said)) = map.get("error")
        && !said.trim().is_empty()
    {
        return said.trim().to_string();
    }
    let head = String::from_utf8_lossy(&body[..body.len().min(80)])
        .trim()
        .replace('\n', " ");
    if head.is_empty() {
        UNAUTHORIZED.to_string()
    } else {
        format!("no JSON body: {head}")
    }
}

/// Port of `_request_refusal_note` (`ryuufixes.py:558`).
pub fn request_refusal_note(cookie: &str, key: &str) -> String {
    let _ = cookie;
    if !key.trim().is_empty() {
        return format!(
            "  An API key was sent as {KEY_HEADER}, which is the route that works on these endpoints, so this refusal is the key itself: wrong, expired or revoked. `zaku auth ryuu --key` replaces it, or set `ZY_RYUU_KEY` for one run."
        );
    }
    format!(
        "  Only {KEY_HEADER} is accepted on the request endpoints: a session cookie is ignored there and answers the same 403 as sending nothing (measured 2026-10-26). Set `ZY_RYUU_KEY`, pass `--ryuu-key`, or store one with `zaku auth ryuu --key`."
    )
}

/// Port of `_refusal_note` (`ryuufixes.py:580`).
pub fn refusal_note(cookie: &str, key: &str) -> String {
    let has_cookie = !cookie.trim().is_empty();
    let has_key = !key.trim().is_empty();
    if has_key && has_cookie {
        return format!(
            "  A session cookie and an API key were both sent ({KEY_HEADER}). Ryuu refused both: the session has probably expired, and the key is wrong, expired, or does not cover fix archives. `zaku auth ryuu --cookie` replaces the session."
        );
    }
    if has_key {
        return format!(
            "  An API key was sent as {KEY_HEADER}, which is the route measured to work here, so this refusal is the key itself: wrong, expired, or revoked. `zaku auth ryuu --key` replaces it; a session cookie (`zaku auth ryuu --cookie`) also works."
        );
    }
    format!(
        "  Log in at {BASE} once, then `zaku auth ryuu --cookie` and paste the session cookie -- or set `ZY_RYUU_KEY` with an API key."
    )
}

/// Port of `request_url` (`ryuufixes.py:637`).
pub fn request_url(kind: &str, appid: &str, branch: &str) -> Result<String, String> {
    let Some((_, path)) = REQUEST_PATHS.iter().find(|(name, _)| *name == kind) else {
        return Err(unreachable(format!(
            "{} is not a Ryuu request. The three are update, game, branch. Nothing was sent.",
            py_repr(kind)
        )));
    };
    let wanted = appid.trim();
    if wanted.is_empty() || !wanted.chars().all(|ch| ch.is_ascii_digit()) {
        return Err(unreachable(format!(
            "{} is not a Steam app id, and every request endpoint is keyed by one: /request asks for the game, /requestupdate for the build Steam serves now, /requestbranch for a branch of it. Nothing was sent.",
            py_repr(wanted)
        )));
    }
    if kind == "branch" && branch.trim().is_empty() {
        return Err(unreachable(
            "`requestbranch` needs a branch name -- it is the thing being requested. Pass one with --ryuu-branch. Nothing was sent.",
        ));
    }
    let mut url = format!("{BASE}{path}?appid={wanted}");
    if !branch.trim().is_empty() {
        url.push_str("&branch=");
        url.push_str(&percent_encode(branch.trim()));
    }
    Ok(url)
}

/// Port of `request` (`ryuufixes.py:664`). Returns `(status, body text)`.
pub fn request(
    kind: &str,
    appid: &str,
    branch: &str,
    cookie: &str,
    key: &str,
) -> Result<(i64, String), String> {
    let url = request_url(kind, appid, branch)?;
    let auth = credential_headers(cookie, key);
    if auth.is_empty() {
        return Err(unauthenticated(format!(
            "a request to Ryuu needs a credential: a session cookie (`zaku auth ryuu --cookie`) or an API key (`{KEY_HEADER}`, from `ZY_RYUU_KEY`, `--ryuu-key` or `zaku auth ryuu --key`). `/api` documents the same three-way auth on the request endpoints as on the generator. Nothing was sent."
        )));
    }
    let mut headers = vec![("User-Agent".to_string(), USER_AGENT.to_string())];
    headers.extend(auth);
    let response = http_get(&url, &headers, TIMEOUT)
        .map_err(|error| unreachable(format!("could not reach {url}: {error}")))?;
    let status = response.status;
    if status == 401 || status == 403 {
        return Err(unauthenticated(format!(
            "Ryuu refused the request ({status}): {}\n{}",
            refusal_said(&response.body),
            request_refusal_note(cookie, key)
        )));
    }
    let body = String::from_utf8_lossy(&response.body[..response.body.len().min(65536)])
        .trim()
        .to_string();
    Ok((status, body))
}

// ---------------------------------------------------------- the shapes as JSON

fn marker_attrs<'a>(value: &'a Value, class: &str) -> Option<&'a Map<String, Value>> {
    let map = value.as_object()?;
    if map.get("$object").and_then(Value::as_str) != Some(class) {
        return None;
    }
    map.get("attrs")?.as_object()
}

fn fix_text(attrs: &Map<String, Value>, key: &str) -> String {
    match attrs.get(key) {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

fn fix_attrs(fix: &Value) -> Option<&Map<String, Value>> {
    marker_attrs(fix, "RyuuFix")
}

/// `RyuuFix.is_rar`.
pub fn is_rar(fix: &Value) -> bool {
    fix_attrs(fix)
        .map(|attrs| fix_text(attrs, "filename").to_lowercase().ends_with(".rar"))
        .unwrap_or(false)
}

/// `RyuuFix.applicable`.
pub fn applicable(fix: &Value) -> bool {
    fix_attrs(fix)
        .map(|attrs| {
            let filename = fix_text(attrs, "filename");
            !filename.is_empty() && !filename.to_lowercase().ends_with(".rar")
        })
        .unwrap_or(false)
}

/// `RyuuFix.refusal`.
pub fn refusal(fix: &Value) -> String {
    let attrs = fix_attrs(fix).cloned().unwrap_or_default();
    let filename = fix_text(&attrs, "filename");
    if filename.is_empty() {
        return "the catalogue names no archive for this fix".to_string();
    }
    if filename.to_lowercase().ends_with(".rar") {
        return format!(
            "{filename} is a .rar and `zaku fixapply` reads a zip. Unpack it yourself and pass the result with --from."
        );
    }
    String::new()
}

/// `RyuuFix.to_dict`.
pub fn fix_to_dict(fix: &Value) -> Value {
    let empty = Map::new();
    let attrs = fix_attrs(fix).unwrap_or(&empty);
    let badges = attrs
        .get("badges")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    json!({
        "appid": fix_text(attrs, "appid"),
        "name": fix_text(attrs, "name"),
        "filename": fix_text(attrs, "filename"),
        "size": fix_text(attrs, "size_text"),
        "badges": badges,
        "steps": fix_text(attrs, "steps"),
        "applicable": applicable(fix),
        "refusal": refusal(fix),
    })
}

/// `RyuuGame.to_dict`.
pub fn game_to_dict(game: &Value) -> Value {
    let empty = Map::new();
    let attrs = marker_attrs(game, "RyuuGame").unwrap_or(&empty);
    let fixes = attrs
        .get("fixes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    json!({
        "appid": fix_text(attrs, "appid"),
        "name": fix_text(attrs, "name"),
        "fix_count": fixes.len(),
        "fixes": fixes.iter().map(fix_to_dict).collect::<Vec<_>>(),
    })
}

pub fn game_attrs(game: &Value) -> Option<&Map<String, Value>> {
    marker_attrs(game, "RyuuGame")
}

pub fn game_fixes(game: &Value) -> Vec<Value> {
    game_attrs(game)
        .and_then(|attrs| attrs.get("fixes"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Port of `fetch` (`ryuufixes.py:728`). Returns `(path, bytes, members)`.
pub fn fetch_report(
    fix: &Value,
    dest: &str,
    cookie: &str,
    dry_run: bool,
    key: &str,
    dest_is_dir: bool,
) -> Result<(String, usize, usize), String> {
    let attrs = fix_attrs(fix).cloned().unwrap_or_default();
    let filename = fix_text(&attrs, "filename");
    let url = fix_text(&attrs, "url");
    if filename.to_lowercase().ends_with(".rar") {
        return Err(unreachable(format!(
            "{filename} is a rar archive and `zaku fixapply` reads a zip. Unpack it yourself and pass the result with --from, or the game is left alone. Nothing has been written."
        )));
    }
    let expanded = expand_user(dest);
    let out = if dest_is_dir
        || std::path::Path::new(&expanded).is_dir()
        || dest.ends_with('/')
        || dest.ends_with('\\')
    {
        std::path::Path::new(&expanded)
            .join(&filename)
            .to_string_lossy()
            .to_string()
    } else {
        expanded
    };
    if dry_run {
        return Ok((out, 0, 0));
    }
    if let Some(parent) = std::path::Path::new(&out).parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| unreachable(error.to_string()))?;
    }
    let auth = credential_headers(cookie, key);
    if auth.is_empty() {
        return Err(unauthenticated(format!(
            "{filename} needs a Ryuu credential: a session cookie (`zaku auth ryuu --cookie`) or an API key (`{KEY_HEADER}`, from `ZY_RYUU_KEY`, `--ryuu-key` or `zaku auth ryuu --key`). Listing fixes needs neither. Nothing has been written."
        )));
    }
    let (_status, body, headers) = match get(&url, Some(&auth), TIMEOUT) {
        Ok(value) => value,
        Err(error) if error.starts_with("ryuufixes.Unauthenticated: ") => {
            return Err(unauthenticated(format!(
                "{}\n{}",
                error.trim_start_matches("ryuufixes.Unauthenticated: "),
                refusal_note(cookie, key)
            )));
        }
        Err(error) => return Err(error),
    };
    let declared = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.trim().to_string());
    if let Some(declared) = declared
        && !declared.is_empty()
        && declared.chars().all(|ch| ch.is_ascii_digit())
    {
        let promised: usize = declared.parse().unwrap_or(0);
        if body.len() != promised {
            return Err(unreachable(format!(
                "{filename}: the server promised {declared} bytes and sent {}. Refusing to write a partial archive -- a truncated fix is a half-patched game. Nothing has been written.",
                body.len()
            )));
        }
    }
    if body.len() < 4 || body[..4] != ZIP_MAGIC {
        let start = &body[..body.len().min(4)];
        let head = String::from_utf8_lossy(&body[..body.len().min(120)]).into_owned();
        return Err(unreachable(format!(
            "{filename} did not arrive as a zip archive (it starts {}, not {}): {head}. Refusing rather than writing a file named .zip that is not one. Nothing has been written.",
            bytes_repr(start),
            bytes_repr(&ZIP_MAGIC)
        )));
    }
    let archive = zip::ZipArchive::new(std::io::Cursor::new(body.clone())).map_err(|error| {
        unreachable(format!(
            "{filename} is not a readable zip ({error}). Nothing has been written."
        ))
    })?;
    let members = archive.len();
    std::fs::write(&out, &body).map_err(|error| unreachable(error.to_string()))?;
    Ok((out, body.len(), members))
}

/// Port of `fetch` (`ryuufixes.py:728`).
pub fn fetch(
    fix: &Value,
    dest: &str,
    cookie: &str,
    dry_run: bool,
    key: &str,
    dest_is_dir: bool,
) -> Result<String, String> {
    fetch_report(fix, dest, cookie, dry_run, key, dest_is_dir).map(|(path, _, _)| path)
}

fn expand_user(raw: &str) -> String {
    if raw == "~" {
        return home_dir().unwrap_or_else(|| raw.to_string());
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = home_dir()
    {
        return format!("{home}/{rest}");
    }
    raw.to_string()
}

fn home_dir() -> Option<String> {
    #[cfg(windows)]
    {
        std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .ok()
    }
    #[cfg(not(windows))]
    {
        std::env::var("HOME").ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    #[allow(clippy::type_complexity)]
    fn offline_request_urls_headers_and_errors() {
        let seen: Arc<Mutex<Vec<(String, Vec<(String, String)>)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let seen_fake = seen.clone();
        set_http(Box::new(move |url, headers, _timeout| {
            seen_fake
                .lock()
                .unwrap()
                .push((url.to_string(), headers.to_vec()));
            Ok(HttpResponse {
                status: 200,
                body: b"queued".to_vec(),
                headers: Vec::new(),
            })
        }));

        let err = request("update", "abc", "", "c", "k").unwrap_err();
        assert!(err.starts_with("ryuufixes.Unreachable:"), "{err}");
        assert!(err.contains("not a Steam app id"), "{err}");

        let err = request("branch", "730", "", "c", "k").unwrap_err();
        assert!(err.contains("needs a branch name"), "{err}");

        let err = request("update", "730", "", "", "").unwrap_err();
        assert!(err.starts_with("ryuufixes.Unauthenticated:"), "{err}");

        let (status, body) = request("update", "730", "", "cookie-v", "key-v").unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, "queued");
        let calls = seen.lock().unwrap();
        let call = calls
            .iter()
            .find(|(url, _)| url.contains("appid=730"))
            .unwrap();
        assert!(
            call.1
                .iter()
                .any(|(k, v)| k == "Cookie" && v == "session=cookie-v")
        );
        assert!(
            call.1
                .iter()
                .any(|(k, v)| k == "X-Auth-Key" && v == "key-v")
        );
    }
}
