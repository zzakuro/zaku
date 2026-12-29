//! The Rust port of `gamefixes.py`: catalogue and fix parsing, and fix description.
//!
//! Network, environment and process-cache exports stay in Python; the pure parsers and
//! `describe` are ported here.

#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

const SLOT_MANIFEST: &str = "manifest";
const SLOT_FIX: &str = "fix";
pub const API_BASE: &str = "https://lua.tools";
pub const TIMEOUT: i64 = 60;
pub const USER_AGENT: &str = "zaku/1 (+https://localhost)";
pub const SLOTS: [&str; 2] = [SLOT_MANIFEST, SLOT_FIX];
pub const DAILY_LIMIT: i64 = 25;
pub const ENV_TOKEN: &str = "ZY_FIXES_TOKEN";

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
    _method: &str,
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
        default_http("GET", url, headers, timeout)
    }
}

#[derive(Clone, Default)]
struct Tag {
    id: String,
    name: String,
    slug: String,
    color: String,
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

fn object_value(class: &str, attrs: Value) -> Value {
    let mut map = Map::new();
    map.insert("$object".to_string(), Value::String(class.to_string()));
    map.insert("attrs".to_string(), attrs);
    Value::Object(map)
}

fn tag_value(tag: &Tag) -> Value {
    object_value(
        "Tag",
        json!({
            "id": tag.id,
            "name": tag.name,
            "slug": tag.slug,
            "color": tag.color,
        }),
    )
}

fn text_field(map: &Map<String, Value>, key: &str) -> String {
    match map.get(key) {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

fn tag_from_map(map: &Map<String, Value>) -> Tag {
    Tag {
        id: text_field(map, "id"),
        name: text_field(map, "name"),
        slug: text_field(map, "slug"),
        color: text_field(map, "color"),
    }
}

fn tag_of(value: Option<&Value>) -> Tag {
    match value {
        Some(Value::Object(map)) => tag_from_map(map),
        _ => Tag::default(),
    }
}

fn parse_py_int(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    let (negative, rest) = if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (false, rest)
    } else {
        (false, trimmed)
    };
    if rest.is_empty() {
        return None;
    }
    let mut digits = String::new();
    let mut digit_before = false;
    for ch in rest.chars() {
        if ch == '_' {
            if !digit_before {
                return None;
            }
            digit_before = false;
            continue;
        }
        let digit = ch.to_digit(10)?;
        digits.push(char::from_digit(digit, 10)?);
        digit_before = true;
    }
    if !digit_before || digits.is_empty() {
        return None;
    }
    let signed = if negative {
        format!("-{digits}")
    } else {
        digits
    };
    if let Ok(number) = signed.parse::<i64>() {
        return Some(json!(number));
    }
    let canonical = signed.trim_start_matches('0');
    let canonical = if canonical.is_empty() {
        "0"
    } else if signed.starts_with('-') && canonical != "0" {
        return Some(json!({"$int": format!("-{}", canonical.trim_start_matches('-'))}));
    } else {
        canonical
    };
    Some(json!({"$int": canonical}))
}

fn as_int(value: Option<&Value>) -> Value {
    match value {
        Some(Value::Bool(flag)) => json!(if *flag { 1 } else { 0 }),
        Some(Value::Number(number)) => {
            if let Some(value) = number.as_i64() {
                json!(value)
            } else if let Some(value) = number.as_u64() {
                if value <= i64::MAX as u64 {
                    json!(value as i64)
                } else {
                    json!({"$int": value.to_string()})
                }
            } else {
                match number.as_f64() {
                    Some(value) if value.is_finite() => {
                        let truncated = value.trunc();
                        if truncated >= i64::MIN as f64 && truncated <= i64::MAX as f64 {
                            json!(truncated as i64)
                        } else {
                            json!({"$int": format!("{truncated:.0}")})
                        }
                    }
                    _ => json!(0),
                }
            }
        }
        Some(Value::String(text)) => parse_py_int(text).unwrap_or_else(|| json!(0)),
        _ => json!(0),
    }
}

fn flag(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => {
            let lowered = text.trim().to_lowercase();
            lowered == "1" || lowered == "true" || lowered == "yes"
        }
        Some(Value::Number(number)) => {
            if let Some(value) = number.as_i64() {
                value != 0
            } else if let Some(value) = number.as_u64() {
                value != 0
            } else {
                number.as_f64().is_some_and(|value| value != 0.0)
            }
        }
        _ => false,
    }
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => {
            if let Some(value) = number.as_i64() {
                value != 0
            } else if let Some(value) = number.as_u64() {
                value != 0
            } else {
                number.as_f64().is_some_and(|value| value != 0.0)
            }
        }
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

fn parse_object(body: &[u8]) -> Result<Map<String, Value>, String> {
    let text = String::from_utf8_lossy(body).into_owned();
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(other) => Err(format!(
            "gamefixes.Unreachable: the fix catalogue answered with {}, not an object",
            json_type(&other)
        )),
        Err(error) => Err(format!(
            "gamefixes.Unreachable: the fix catalogue did not answer with JSON ({error})"
        )),
    }
}

/// Port of `parse_catalogue` (`gamefixes.py:283`).
pub fn parse_catalogue(body: Vec<u8>) -> Result<serde_json::Value, String> {
    let data = parse_object(&body)?;
    let raw_games: Vec<&Map<String, Value>> = match data.get("games") {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_object).collect(),
        _ => Vec::new(),
    };
    let raw_tags: Vec<&Value> = match data.get("tags") {
        Some(Value::Array(items)) => items.iter().collect(),
        _ => Vec::new(),
    };
    let tags: Vec<Tag> = raw_tags.iter().map(|tag| tag_of(Some(tag))).collect();
    let mut by_id: HashMap<String, Tag> = HashMap::new();
    for tag in &tags {
        if !tag.id.is_empty() {
            by_id.insert(tag.id.clone(), tag.clone());
        }
    }
    let mut games: Vec<Value> = Vec::new();
    for raw in raw_games {
        let ids: Vec<&Value> = match raw.get("tags") {
            Some(Value::Array(items)) => items.iter().collect(),
            _ => Vec::new(),
        };
        let mut game_tags: Vec<Value> = Vec::new();
        for entry in ids {
            let Some(entry_map) = entry.as_object() else {
                continue;
            };
            let raw_tag = tag_from_map(entry_map);
            let chosen = by_id.get(&raw_tag.id).cloned().unwrap_or(raw_tag);
            game_tags.push(tag_value(&chosen));
        }
        games.push(object_value(
            "Game",
            json!({
                "appid": text_field(raw, "appid"),
                "name": text_field(raw, "name"),
                "header_image": text_field(raw, "header_image"),
                "fix_count": as_int(raw.get("fixCount")),
                "tags": game_tags,
            }),
        ));
    }
    let tags_json: Vec<Value> = tags.iter().map(tag_value).collect();
    Ok(object_value(
        "Catalogue",
        json!({"games": games, "tags": tags_json}),
    ))
}

/// Port of `parse_fixes` (`gamefixes.py:299`).
pub fn parse_fixes(body: Vec<u8>, appid: String) -> Result<Vec<serde_json::Value>, String> {
    let data = parse_object(&body)?;
    let raw_fixes: Vec<&Value> = match data.get("fixes") {
        Some(Value::Array(items)) => items.iter().collect(),
        _ => Vec::new(),
    };
    let data_appid = text_field(&data, "appid");
    let named = if data_appid.is_empty() {
        appid
    } else {
        data_appid
    };
    let mut out = Vec::new();
    for raw in raw_fixes {
        let Some(map) = raw.as_object() else {
            continue;
        };
        let ids: Vec<&Value> = match map.get("tags") {
            Some(Value::Array(items)) => items.iter().collect(),
            _ => Vec::new(),
        };
        let fix_tags: Vec<Value> = ids
            .iter()
            .filter(|tag| tag.is_object())
            .map(|tag| tag_value(&tag_of(Some(tag))))
            .collect();
        out.push(object_value(
            "Fix",
            json!({
                "id": text_field(map, "id"),
                "appid": named,
                "title": text_field(map, "title"),
                "description": text_field(map, "description"),
                "tags": fix_tags,
                "has_manifest": flag(map.get("hasManifest")),
                "has_fix": flag(map.get("hasFix")),
                "manifest_filename": text_field(map, "manifestFilename"),
                "fix_filename": text_field(map, "fixFilename"),
                "created_at": text_field(map, "createdAt"),
            }),
        ));
    }
    Ok(out)
}

fn display(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::Number(number) => number.to_string(),
        Value::Null => "None".to_string(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(display).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, value)| format!("'{}': {}", key, display(value)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn tag_name(item: &Value, index: usize) -> Result<String, String> {
    match item {
        Value::Object(map) => {
            let is_tag = map.get("$object").and_then(Value::as_str) == Some("Tag");
            if is_tag && map.contains_key("attrs") {
                match map.get("attrs") {
                    Some(Value::Object(attrs)) => match attrs.get("name") {
                        None => Ok(String::new()),
                        Some(Value::String(name)) => Ok(name.clone()),
                        Some(other) => Err(format!(
                            "TypeError: sequence item {index}: expected str instance, {} found",
                            json_type(other)
                        )),
                    },
                    _ => Err("AttributeError: 'dict' object has no attribute 'name'".to_string()),
                }
            } else {
                Err("AttributeError: 'dict' object has no attribute 'name'".to_string())
            }
        }
        other => Err(format!(
            "AttributeError: '{}' object has no attribute 'name'",
            json_type(other)
        )),
    }
}

/// Port of `describe` (`gamefixes.py:565`).
pub fn describe(fix: serde_json::Value) -> Result<String, String> {
    let attrs: Map<String, Value> = match &fix {
        Value::Object(map)
            if map.get("$object").and_then(Value::as_str) == Some("Fix")
                && map.contains_key("attrs") =>
        {
            match map.get("attrs") {
                Some(Value::Object(attrs)) => attrs.clone(),
                _ => {
                    return Err(
                        "AttributeError: 'dict' object has no attribute 'has_slot'".to_string()
                    );
                }
            }
        }
        other => {
            return Err(format!(
                "AttributeError: '{}' object has no attribute 'has_slot'",
                json_type(other)
            ));
        }
    };
    let has_manifest = truthy(attrs.get("has_manifest"));
    let has_fix = truthy(attrs.get("has_fix"));
    let tag_values: Vec<&Value> = match attrs.get("tags") {
        None => Vec::new(),
        Some(Value::Array(items)) => items.iter().collect(),
        Some(Value::Null) => {
            return Err("TypeError: 'NoneType' object is not iterable".to_string());
        }
        Some(Value::String(text)) => {
            if text.is_empty() {
                Vec::new()
            } else {
                return Err("AttributeError: 'str' object has no attribute 'name'".to_string());
            }
        }
        Some(Value::Number(_)) | Some(Value::Bool(_)) => {
            return Err(format!(
                "TypeError: '{}' object is not iterable",
                json_type(attrs.get("tags").unwrap_or(&Value::Null))
            ));
        }
        Some(Value::Object(_)) => {
            return Err("AttributeError: 'dict' object has no attribute 'name'".to_string());
        }
    };
    let mut names: Vec<String> = Vec::with_capacity(tag_values.len());
    for (index, item) in tag_values.iter().enumerate() {
        names.push(tag_name(item, index)?);
    }
    let joined = names.join(", ");
    let tags_text = if joined.is_empty() {
        "untagged".to_string()
    } else {
        joined
    };
    let title = attrs.get("title");
    let build = if truthy(title) {
        format!("build {}", display(title.unwrap_or(&Value::Null)))
    } else {
        "no build id".to_string()
    };
    let mut slots: Vec<&str> = Vec::new();
    if has_manifest {
        slots.push(SLOT_MANIFEST);
    }
    if has_fix {
        slots.push(SLOT_FIX);
    }
    let slot_text = if slots.is_empty() {
        "none".to_string()
    } else {
        slots.join("+")
    };
    Ok(format!("{build}  [{tags_text}]  slots: {slot_text}"))
}

// ------------------------------------------------------------------ network

fn unreachable(message: impl Into<String>) -> String {
    format!("gamefixes.Unreachable: {}", message.into())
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

/// Port of `env_token` (`gamefixes.py:92`).
pub fn env_token() -> String {
    std::env::var("ZY_FIXES_TOKEN")
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Port of `is_guest` (`gamefixes.py:115`).
pub fn is_guest() -> bool {
    env_token().is_empty()
}

/// Port of `_get` (`gamefixes.py:352`): return `(status, body)`.
pub fn get(url: &str, token: &str) -> Result<(i64, Vec<u8>), String> {
    let mut headers = vec![("User-Agent".to_string(), USER_AGENT.to_string())];
    if !token.is_empty() {
        headers.push(("Authorization".to_string(), format!("Bearer {token}")));
    }
    match http_get(url, &headers, TIMEOUT) {
        Ok(response) => Ok((response.status, response.body)),
        Err(error) => Err(unreachable(format!("{url} -> {error}"))),
    }
}

static CATALOGUE: Mutex<Option<Value>> = Mutex::new(None);

/// Port of `listings` (`gamefixes.py:401`). Memoised per process.
pub fn listings() -> Result<Value, String> {
    listings_with(false)
}

/// `listings(refresh=True)` from `gamefixes.py`.
pub fn listings_with(refresh: bool) -> Result<Value, String> {
    if !refresh {
        let guard = CATALOGUE.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(cached) = guard.as_ref() {
            return Ok(cached.clone());
        }
    }
    let (status, body) = get(&format!("{API_BASE}/api/denuvo/listings"), "")?;
    if status != 200 {
        return Err(unreachable(format!(
            "the fix catalogue answered HTTP {status}"
        )));
    }
    let parsed = parse_catalogue(body)?;
    let mut guard = CATALOGUE.lock().unwrap_or_else(|error| error.into_inner());
    *guard = Some(parsed.clone());
    Ok(parsed)
}

/// Port of `fixes` (`gamefixes.py:418`).
pub fn fixes(appid: &str) -> Result<Vec<Value>, String> {
    let app = appid.trim().to_string();
    if app.is_empty() {
        return Err(unreachable("no app id given"));
    }
    let (status, body) = get(&format!("{API_BASE}/api/denuvo/fixes?appid={app}"), "")?;
    if status == 404 {
        return Ok(Vec::new());
    }
    if status != 200 {
        return Err(unreachable(format!(
            "the fix list for app {app} answered HTTP {status}"
        )));
    }
    parse_fixes(body, app)
}

fn marker_attrs_ref<'a>(value: &'a Value, class: &str) -> Option<&'a Map<String, Value>> {
    let map = value.as_object()?;
    if map.get("$object").and_then(Value::as_str) != Some(class) {
        return None;
    }
    map.get("attrs")?.as_object()
}

fn attr_str(attrs: &Map<String, Value>, key: &str) -> String {
    match attrs.get(key) {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

fn attr_bool(attrs: &Map<String, Value>, key: &str) -> bool {
    truthy(attrs.get(key))
}

/// Port of `find_game` (`gamefixes.py:437`).
pub fn find_game(query: &str) -> Result<Option<Value>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(None);
    }
    let catalogue = listings()?;
    let matches = search(&catalogue, q);
    for game in &matches {
        if game_appid(game) == q {
            return Ok(Some(game.clone()));
        }
    }
    Ok(matches.into_iter().next())
}

/// Port of `resolve` (`gamefixes.py:476`).
pub fn resolve(query: &str) -> Result<Value, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(object_value(
            "Resolved",
            json!({"appid": "", "name": "", "in_catalogue": false,
                   "note": "no app id or name given"}),
        ));
    }
    if q.chars().all(|ch| ch.is_ascii_digit()) {
        let catalogue = listings()?;
        let found = by_appid(&catalogue, q);
        let (name, note) = match found.as_ref() {
            Some(game) => (game_name(game), String::new()),
            None => (
                String::new(),
                format!(
                    "app {q} is not in the fix catalogue ({} games)",
                    catalogue_games(&catalogue).len()
                ),
            ),
        };
        return Ok(object_value(
            "Resolved",
            json!({"appid": q, "name": name, "in_catalogue": found.is_some(),
                   "note": note}),
        ));
    }
    match find_game(q)? {
        None => Ok(object_value(
            "Resolved",
            json!({"appid": "", "name": "", "in_catalogue": false,
                   "note": format!("no game in the catalogue is called {}", py_repr(q))}),
        )),
        Some(game) => Ok(object_value(
            "Resolved",
            json!({"appid": game_appid(&game), "name": game_name(&game),
                   "in_catalogue": true, "note": ""}),
        )),
    }
}

/// Port of `download` (`gamefixes.py:504`). Returns the written path.
pub fn download(fix_id: &str, slot: &str, dest: &str, token: &str) -> Result<String, String> {
    let bearer = {
        let given = token.trim();
        if given.is_empty() {
            env_token()
        } else {
            given.to_string()
        }
    };
    if bearer.is_empty() {
        return Err(unreachable(format!(
            "downloading a fix's {slot} needs a lua.tools access token, and this run is a guest -- none is configured. Run `/login` in the LuaTools Discord bot, then `zaku auth luatools --code <CODE>`; the session that stores renews itself. Setting {ENV_TOKEN} directly also works. Browsing needs no token: `zaku fixes` works as a guest. Downloads are capped at {DAILY_LIMIT} per day server-side."
        )));
    }
    let fix = fix_id.trim();
    if fix.is_empty() {
        return Err(unreachable("no fix id given"));
    }
    if slot != SLOT_MANIFEST && slot != SLOT_FIX {
        return Err(unreachable(format!(
            "{} is not a slot; it is {} or {}",
            py_repr(slot),
            py_repr(SLOT_MANIFEST),
            py_repr(SLOT_FIX)
        )));
    }
    let (status, body) = get(
        &format!("{API_BASE}/api/denuvo/download?fix={fix}&slot={slot}"),
        &bearer,
    )?;
    if status == 401 {
        return Err(unreachable(
            "lua.tools rejected the token (HTTP 401); it has expired or been revoked. Refresh it and try again.",
        ));
    }
    if status != 200 {
        return Err(unreachable(format!(
            "the fix download answered HTTP {status}"
        )));
    }
    let text = String::from_utf8_lossy(&body).into_owned();
    let parsed: Value = serde_json::from_str(&text).map_err(|error| {
        unreachable(format!(
            "the fix download did not answer with a URL ({error})"
        ))
    })?;
    let url = match parsed.as_object() {
        Some(map) => match map.get("url") {
            Some(Value::String(text)) => text.clone(),
            _ => String::new(),
        },
        None => {
            return Err(unreachable(
                "the fix download did not answer with a URL ('dict' object has no attribute 'get')",
            ));
        }
    };
    if url.is_empty() {
        return Err(unreachable("the fix download answered with an empty URL"));
    }
    let out_path = expand_user(dest);
    let out = std::path::PathBuf::from(&out_path);
    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|error| unreachable(format!("{url} -> {error}")))?;
    }
    let headers = vec![("User-Agent".to_string(), USER_AGENT.to_string())];
    let response = http_get(&url, &headers, TIMEOUT)
        .map_err(|error| unreachable(format!("{url} -> {error}")))?;
    if response.status >= 400 {
        return Err(unreachable(format!("{url} -> HTTP Error 404: Not Found")));
    }
    std::fs::write(&out, &response.body)
        .map_err(|error| unreachable(format!("{url} -> {error}")))?;
    Ok(out_path)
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

// ---------------------------------------------------------- the shapes as JSON

pub fn tag_to_dict(tag: &Value) -> Value {
    let empty = Map::new();
    let attrs = marker_attrs_ref(tag, "Tag").unwrap_or(&empty);
    json!({
        "id": attr_str(attrs, "id"),
        "name": attr_str(attrs, "name"),
        "slug": attr_str(attrs, "slug"),
        "color": attr_str(attrs, "color"),
    })
}

fn game_appid(game: &Value) -> String {
    marker_attrs_ref(game, "Game")
        .map(|attrs| attr_str(attrs, "appid"))
        .unwrap_or_default()
}

fn game_name(game: &Value) -> String {
    marker_attrs_ref(game, "Game")
        .map(|attrs| attr_str(attrs, "name"))
        .unwrap_or_default()
}

/// `Game.to_dict`.
pub fn game_to_dict(game: &Value) -> Value {
    let empty = Map::new();
    let attrs = marker_attrs_ref(game, "Game").unwrap_or(&empty);
    let tags: Vec<Value> = attrs
        .get("tags")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(tag_to_dict).collect())
        .unwrap_or_default();
    let fix_count = attrs.get("fix_count").cloned().unwrap_or(json!(0));
    json!({
        "appid": attr_str(attrs, "appid"),
        "name": attr_str(attrs, "name"),
        "fix_count": fix_count,
        "tags": tags,
    })
}

/// `Fix.to_dict`.
pub fn fix_to_dict(fix: &Value) -> Value {
    let empty = Map::new();
    let attrs = marker_attrs_ref(fix, "Fix").unwrap_or(&empty);
    let tags: Vec<Value> = attrs
        .get("tags")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(tag_to_dict).collect())
        .unwrap_or_default();
    json!({
        "id": attr_str(attrs, "id"),
        "appid": attr_str(attrs, "appid"),
        "title": attr_str(attrs, "title"),
        "description": attr_str(attrs, "description"),
        "tags": tags,
        "has_manifest": attr_bool(attrs, "has_manifest"),
        "has_fix": attr_bool(attrs, "has_fix"),
        "manifest_filename": attr_str(attrs, "manifest_filename"),
        "fix_filename": attr_str(attrs, "fix_filename"),
        "created_at": attr_str(attrs, "created_at"),
    })
}

/// `Resolved.to_dict`.
pub fn resolved_to_dict(resolved: &Value) -> Value {
    let empty = Map::new();
    let attrs = marker_attrs_ref(resolved, "Resolved").unwrap_or(&empty);
    json!({
        "appid": attr_str(attrs, "appid"),
        "name": attr_str(attrs, "name"),
        "in_catalogue": attr_bool(attrs, "in_catalogue"),
        "note": attr_str(attrs, "note"),
    })
}

/// `Catalogue.to_dict`.
pub fn catalogue_to_dict(catalogue: &Value) -> Value {
    let games = catalogue_games(catalogue);
    let tags = catalogue_tags(catalogue);
    let game_count = games.len();
    let tag_count = tags.len();
    json!({
        "games": games.iter().map(game_to_dict).collect::<Vec<_>>(),
        "tags": tags.iter().map(tag_to_dict).collect::<Vec<_>>(),
        "game_count": game_count,
        "tag_count": tag_count,
    })
}

pub fn catalogue_games(catalogue: &Value) -> Vec<Value> {
    marker_attrs_ref(catalogue, "Catalogue")
        .and_then(|attrs| attrs.get("games"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub fn catalogue_tags(catalogue: &Value) -> Vec<Value> {
    marker_attrs_ref(catalogue, "Catalogue")
        .and_then(|attrs| attrs.get("tags"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub fn by_appid(catalogue: &Value, appid: &str) -> Option<Value> {
    catalogue_games(catalogue)
        .into_iter()
        .find(|game| game_appid(game) == appid)
}

fn game_matches(game: &Value, query: &str) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    let name = game_name(game);
    let appid = game_appid(game);
    name.to_lowercase().contains(&q.to_lowercase()) || appid.contains(q)
}

pub fn search(catalogue: &Value, query: &str) -> Vec<Value> {
    catalogue_games(catalogue)
        .into_iter()
        .filter(|game| game_matches(game, query))
        .collect()
}

fn tag_slug(tag: &Value) -> String {
    marker_attrs_ref(tag, "Tag")
        .map(|attrs| attr_str(attrs, "slug"))
        .unwrap_or_default()
}

pub fn with_slug(catalogue: &Value, slug: &str) -> Vec<Value> {
    catalogue_games(catalogue)
        .into_iter()
        .filter(|game| {
            marker_attrs_ref(game, "Game")
                .and_then(|attrs| attrs.get("tags"))
                .and_then(Value::as_array)
                .map(|tags| tags.iter().any(|tag| tag_slug(tag) == slug))
                .unwrap_or(false)
        })
        .collect()
}

pub fn tag_slug_name(tag: &Value) -> String {
    marker_attrs_ref(tag, "Tag")
        .map(|attrs| attr_str(attrs, "slug"))
        .unwrap_or_default()
}

pub fn fix_has_slot(fix: &Value, slot: &str) -> bool {
    marker_attrs_ref(fix, "Fix")
        .map(|attrs| {
            if slot == SLOT_MANIFEST {
                attr_bool(attrs, "has_manifest")
            } else {
                attr_bool(attrs, "has_fix")
            }
        })
        .unwrap_or(false)
}

pub fn fix_filename(fix: &Value, slot: &str) -> String {
    let empty = Map::new();
    let attrs = marker_attrs_ref(fix, "Fix").unwrap_or(&empty);
    let given = if slot == SLOT_MANIFEST {
        attr_str(attrs, "manifest_filename")
    } else {
        attr_str(attrs, "fix_filename")
    };
    if !given.is_empty() {
        return given;
    }
    let appid = attr_str(attrs, "appid");
    let app = if appid.is_empty() {
        "unknown".to_string()
    } else {
        appid
    };
    if slot == SLOT_MANIFEST {
        format!("{app}.zip")
    } else {
        format!("{app}_fix.zip")
    }
}

pub fn fix_str(fix: &Value, key: &str) -> String {
    let empty = Map::new();
    let attrs = marker_attrs_ref(fix, "Fix").unwrap_or(&empty);
    attr_str(attrs, key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    #[allow(clippy::type_complexity)]
    fn offline_network_routes_and_download_validation() {
        let seen: Arc<Mutex<Vec<(String, Vec<(String, String)>)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let seen_fake = seen.clone();
        set_http(Box::new(move |url, headers, _timeout| {
            seen_fake
                .lock()
                .unwrap()
                .push((url.to_string(), headers.to_vec()));
            if url.ends_with("/api/denuvo/fixes?appid=404") {
                Ok(HttpResponse {
                    status: 404,
                    body: Vec::new(),
                    headers: Vec::new(),
                })
            } else if url.ends_with("/api/denuvo/fixes?appid=500") {
                Ok(HttpResponse {
                    status: 500,
                    body: b"oops".to_vec(),
                    headers: Vec::new(),
                })
            } else if url.contains("/api/denuvo/download?fix=f1&slot=fix") {
                Ok(HttpResponse {
                    status: 200,
                    body: br#"{"url":"https://example.invalid/file.zip"}"#.to_vec(),
                    headers: Vec::new(),
                })
            } else if url == "https://example.invalid/file.zip" {
                Ok(HttpResponse {
                    status: 200,
                    body: b"PK-fake".to_vec(),
                    headers: Vec::new(),
                })
            } else {
                Ok(HttpResponse {
                    status: 404,
                    body: Vec::new(),
                    headers: Vec::new(),
                })
            }
        }));

        assert!(fixes("404").unwrap().is_empty());
        let err = fixes("500").unwrap_err();
        assert!(err.starts_with("gamefixes.Unreachable:"), "{err}");
        assert!(
            err.contains("the fix list for app 500 answered HTTP 500"),
            "{err}"
        );

        assert!(
            download("", "fix", "x", "tok")
                .unwrap_err()
                .contains("no fix id given")
        );
        assert!(
            download("f1", "other", "x", "tok")
                .unwrap_err()
                .contains("is not a slot")
        );

        let path =
            std::env::temp_dir().join(format!("zaku-gamefixes-test-{}.zip", std::process::id()));
        let path_text = path.to_string_lossy().to_string();
        let written = download("f1", "fix", &path_text, "tok").unwrap();
        assert_eq!(written, path_text);
        assert_eq!(std::fs::read(&path).unwrap(), b"PK-fake");
        let _ = std::fs::remove_file(&path);

        let calls = seen.lock().unwrap();
        let download_call = calls
            .iter()
            .find(|(url, _)| url.contains("/api/denuvo/download"))
            .unwrap();
        assert!(
            download_call
                .1
                .iter()
                .any(|(k, v)| k == "Authorization" && v == "Bearer tok")
        );
    }
}
