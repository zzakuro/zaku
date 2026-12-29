//! The Rust port of `linkfixes.py`: catalogue parsing, archive URL resolution and description.
//!
//! Network and download functions stay in Python; the pure parser, URL planner and text
//! formatter are ported here.

#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};
use std::sync::OnceLock;

const SOURCE_HVAUTO: &str = "hvauto";
const SOURCE_CRAK: &str = "crakfiles";
const URL_HVAUTO: &str = "https://raw.githubusercontent.com/KoriaPolis/HVAuto/main/HV.json";
const URL_CRAK: &str =
    "https://raw.githubusercontent.com/KoriaPolis/CrakFiles/main/crackfiles.json";
const GATED_BUZZ: &str = "buzzheavier.com";
const GATED_VIKING: &str = "vikingfile.com";
const FETCHABLE_HOST: &str = "pixeldrain.com";
pub const USER_AGENT: &str = "zaku/1 (+https://localhost)";
pub const SOURCES: [&str; 2] = [SOURCE_HVAUTO, SOURCE_CRAK];
const TIMEOUT: i64 = 60;
const ZIP_MAGIC: [u8; 4] = [b'P', b'K', 3, 4];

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

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        Some(Value::Number(number)) => {
            if let Some(value) = number.as_i64() {
                value != 0
            } else if let Some(value) = number.as_u64() {
                value != 0
            } else {
                number.as_f64().is_some_and(|value| value != 0.0)
            }
        }
    }
}

fn text_field(map: &Map<String, Value>, key: &str) -> String {
    match map.get(key) {
        Some(Value::String(text)) => text.trim().to_string(),
        _ => String::new(),
    }
}

fn strings_field(value: Option<&Value>) -> Vec<Value> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| match item {
            Value::String(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(Value::String(trimmed.to_string()))
                }
            }
            _ => None,
        })
        .collect()
}

fn object_value(class: &str, attrs: Value) -> Value {
    let mut map = Map::new();
    map.insert("$object".to_string(), Value::String(class.to_string()));
    map.insert("attrs".to_string(), attrs);
    Value::Object(map)
}

fn display(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "None".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(flag)) => {
            if *flag {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Some(Value::Number(number)) => number.to_string(),
        Some(other) => format!("{other}"),
    }
}

fn source_url(source: &str) -> &str {
    match source {
        SOURCE_HVAUTO => URL_HVAUTO,
        SOURCE_CRAK => URL_CRAK,
        _ => "",
    }
}

fn valid_buildid(text: &str) -> bool {
    !text.is_empty() && text.len() <= 12 && text.chars().all(|ch| ch.is_ascii_digit())
}

fn badge_texts(value: Option<&Value>) -> Result<Vec<Value>, String> {
    let selected = match value {
        Some(value) if truthy(Some(value)) => value,
        _ => return Ok(Vec::new()),
    };
    let mut items: Vec<Value> = Vec::new();
    match selected {
        Value::Array(list) => items.extend(list.iter().cloned()),
        Value::String(text) => {
            for ch in text.chars() {
                items.push(Value::String(ch.to_string()));
            }
        }
        Value::Object(map) => {
            for key in map.keys() {
                items.push(Value::String(key.clone()));
            }
        }
        other => {
            return Err(format!(
                "TypeError: '{}' object is not iterable",
                json_type(other)
            ));
        }
    }
    let mut out: Vec<Value> = Vec::new();
    for item in items {
        let text = match &item {
            Value::String(text) => text.trim().to_string(),
            _ => String::new(),
        };
        if !text.is_empty() {
            out.push(Value::String(text));
        }
    }
    Ok(out)
}

fn parse_fixes(
    source: &str,
    url: &str,
    raw: &[Value],
    entry_name: &str,
    buildid: &str,
    source_crack: Option<&Value>,
    original_download: Option<&Value>,
) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for (index, item) in raw.iter().enumerate() {
        let Some(map) = item.as_object() else {
            return Err(format!(
                "linkfixes.Unreachable: {url} fix {index} of {entry_name:?} is not an object (it is {}). The schema has probably changed. Nothing has been written.",
                json_type(item)
            ));
        };
        let href = text_field(map, "href");
        if href.is_empty() {
            return Err(format!(
                "linkfixes.Unreachable: {url} fix {index} of {entry_name:?} has no href -- there is nothing to fetch, and an entry with no link is not a fix. Nothing has been written."
            ));
        }
        if !map.contains_key("filename") && {
            let name_text = text_field(map, "name");
            name_text.is_empty()
        } {
            return Err(format!(
                "linkfixes.Unreachable: {url} fix {index} of {entry_name:?} carries neither a filename nor a name. The schema has probably changed. Nothing has been written."
            ));
        }
        let badges = badge_texts(map.get("badges"))?;
        let fix_attrs = json!({
            "source": source,
            "name": entry_name,
            "buildid": buildid,
            "url": href,
            "filename": text_field(map, "filename"),
            "size_text": text_field(map, "size"),
            "badges": badges,
            "source_crack": strings_field(source_crack),
            "original_download": strings_field(original_download),
        });
        out.push(object_value("LinkFix", fix_attrs));
    }
    Ok(out)
}

/// Port of `parse` (`linkfixes.py:303`).
pub fn parse(source: String, payload: serde_json::Value) -> Result<serde_json::Value, String> {
    if source != SOURCE_HVAUTO && source != SOURCE_CRAK {
        return Err(format!(
            "linkfixes.Unreachable: {source:?} is not a source here. It is 'hvauto' or 'crakfiles'."
        ));
    }
    let url = source_url(&source);
    let raw_entries = match &payload {
        Value::Array(items) => items,
        other => {
            return Err(format!(
                "linkfixes.Unreachable: {url} did not return a JSON array (it returned {}). Refusing rather than reporting an empty catalogue. Nothing has been written.",
                json_type(other)
            ));
        }
    };
    if raw_entries.is_empty() {
        return Err(format!(
            "linkfixes.Unreachable: {url} returned an empty array. It listed entries when this was measured on 2026-10-25, so an empty answer is far more likely to be a broken response than a catalogue that withdrew everything. Refusing rather than reporting an empty catalogue. Nothing has been written."
        ));
    }
    let mut entries: Vec<Value> = Vec::new();
    for (index, raw) in raw_entries.iter().enumerate() {
        let Some(map) = raw.as_object() else {
            return Err(format!(
                "linkfixes.Unreachable: {url} entry {index} is not an object (it is {}). The schema has probably changed. Nothing has been written.",
                json_type(raw)
            ));
        };
        let name = text_field(map, "name");
        let raw_fixes = map.get("fixes");
        if name.is_empty() || !matches!(raw_fixes, Some(Value::Array(_))) {
            return Err(format!(
                "linkfixes.Unreachable: {url} entry {index} has no name or no fixes list (name={name:?}, fixes={}). The schema has probably changed. Nothing has been written.",
                raw_fixes.map(json_type).unwrap_or("NoneType")
            ));
        }
        let Some(Value::Array(fix_items)) = raw_fixes else {
            return Err(format!(
                "linkfixes.Unreachable: {url} entry {index} has no name or no fixes list. The schema has probably changed. Nothing has been written."
            ));
        };
        let buildid = text_field(map, "buildid");
        if !buildid.is_empty() && !valid_buildid(&buildid) {
            return Err(format!(
                "linkfixes.Unreachable: {url} entry {index} has buildid {buildid:?}, which is not a number. A build id, an app id and a depot id are different numbers and this parser will not guess which was sent. Nothing has been written."
            ));
        }
        let fixes = parse_fixes(
            &source,
            url,
            fix_items,
            &name,
            &buildid,
            map.get("source_crack"),
            map.get("original_download"),
        )?;
        entries.push(object_value(
            "Entry",
            json!({"name": name, "buildid": buildid, "fixes": fixes}),
        ));
    }
    Ok(object_value(
        "Catalogue",
        json!({"source": source, "entries": entries}),
    ))
}

fn marker_attrs<'a>(
    value: &'a Value,
    class: &str,
    attribute: &str,
) -> Result<&'a Map<String, Value>, String> {
    if let Value::Object(map) = value {
        if map.get("$object").and_then(Value::as_str) == Some(class) {
            if let Some(Value::Object(attrs)) = map.get("attrs") {
                return Ok(attrs);
            }
            return Err(format!(
                "AttributeError: 'dict' object has no attribute '{attribute}'"
            ));
        }
        if map.len() == 1
            && let Some(Value::Object(inner)) = map.get("$object")
            && inner.get("$object").and_then(Value::as_str) == Some(class)
        {
            if let Some(Value::Object(attrs)) = inner.get("attrs") {
                return Ok(attrs);
            }
            return Err(format!(
                "AttributeError: 'dict' object has no attribute '{attribute}'"
            ));
        }
        return Err(format!(
            "AttributeError: 'dict' object has no attribute '{attribute}'"
        ));
    }
    Err(format!(
        "AttributeError: '{}' object has no attribute '{attribute}'",
        json_type(value)
    ))
}

fn fix_string(attrs: &Map<String, Value>, key: &str) -> String {
    match attrs.get(key) {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

fn fix_host(attrs: &Map<String, Value>) -> Result<String, String> {
    let url = match attrs.get("url") {
        None => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => {
            return Err(format!(
                "AttributeError: '{}' object has no attribute 'split'",
                json_type(other)
            ));
        }
    };
    let Some((_, rest)) = url.split_once("//") else {
        return Ok(String::new());
    };
    let host = rest.split_once('/').map_or(rest, |(before, _)| before);
    Ok(host.to_lowercase())
}

fn fix_extension(attrs: &Map<String, Value>) -> Result<String, String> {
    let filename = match attrs.get("filename") {
        None => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => {
            return Err(format!(
                "AttributeError: '{}' object has no attribute 'lower'",
                json_type(other)
            ));
        }
    };
    let lowered = filename.to_lowercase();
    let Some((_, tail)) = lowered.rsplit_once('.') else {
        return Ok(String::new());
    };
    Ok(format!(".{tail}"))
}

fn fix_applicable(attrs: &Map<String, Value>) -> Result<bool, String> {
    Ok(fix_extension(attrs)? == ".zip")
}

fn pixeldrain_id(url: &str) -> String {
    let trimmed = url.trim();
    let Some(rest) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
    else {
        return String::new();
    };
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let Some(rest) = rest.strip_prefix("pixeldrain.com/u/") else {
        return String::new();
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty()
        || !rest
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return String::new();
    }
    rest.to_string()
}

/// Port of `file_url` (`linkfixes.py:458`).
pub fn file_url(fix: serde_json::Value) -> Result<String, String> {
    let attrs = marker_attrs(&fix, "LinkFix", "host")?;
    let host = fix_host(attrs)?;
    let name = fix_string(attrs, "name");
    let url = fix_string(attrs, "url");
    if host == GATED_BUZZ || host == GATED_VIKING {
        let reason = if host == GATED_BUZZ {
            "Cloudflare's 'Just a moment...' interstitial answers 403 to a plain client; passing it needs a browser"
        } else {
            "the file page redirects (302) into a gated link that a plain client cannot follow"
        };
        return Err(format!(
            "linkfixes.NotFetchable: {name} is hosted on {host}: {reason}. The entry is listed and cannot be fetched by this tool. Open {url} in a browser, or wait for another source to carry the same fix."
        ));
    }
    if host != FETCHABLE_HOST {
        let shown = if host.is_empty() {
            "a URL with no host".to_string()
        } else {
            host.clone()
        };
        return Err(format!(
            "linkfixes.NotFetchable: {name} is hosted on {shown}, which this tool has no reader for. Known hosts: {FETCHABLE_HOST}. Nothing has been written."
        ));
    }
    let file_id = pixeldrain_id(&url);
    if file_id.is_empty() {
        return Err(format!(
            "linkfixes.NotFetchable: {url} is on {host} but is not a /u/<id> link, which is the only shape this tool can turn into a download. Nothing has been written."
        ));
    }
    Ok(format!("https://pixeldrain.com/api/file/{file_id}"))
}

fn align_right(text: &str, width: usize) -> String {
    let len = text.chars().count();
    if len >= width {
        text.to_string()
    } else {
        format!("{}{}", " ".repeat(width - len), text)
    }
}

/// Port of `describe` (`linkfixes.py:642`).
pub fn describe(fix: serde_json::Value) -> Result<String, String> {
    let attrs = marker_attrs(&fix, "LinkFix", "size_text")?;
    let size_text = attrs.get("size_text");
    let size = if truthy(size_text) {
        format!("  {}", display(size_text))
    } else {
        String::new()
    };
    let badges_value = attrs.get("badges");
    let badges = if truthy(badges_value) {
        let joined = match badges_value {
            Some(Value::Array(items)) => {
                let parts: Vec<String> = items.iter().map(|item| display(Some(item))).collect();
                parts.join(", ")
            }
            Some(Value::String(text)) => text
                .chars()
                .map(|ch| ch.to_string())
                .collect::<Vec<_>>()
                .join(", "),
            Some(other) => {
                return Err(format!(
                    "TypeError: '{}' object is not iterable",
                    json_type(other)
                ));
            }
            None => String::new(),
        };
        format!("  [{joined}]")
    } else {
        String::new()
    };
    let filename_value = attrs.get("filename");
    let name = if truthy(filename_value) {
        display(filename_value)
    } else {
        "(no file name in the catalogue)".to_string()
    };
    let applicable = fix_applicable(attrs)?;
    let tail = if applicable {
        ""
    } else {
        "  (cannot be applied -- see below)"
    };
    let host = fix_host(attrs)?;
    let buildid_value = attrs.get("buildid");
    let build = if truthy(buildid_value) {
        display(buildid_value)
    } else {
        "(none)".to_string()
    };
    let build = align_right(&build, 8);
    Ok(format!("build {build}  {name}{size}{badges}  {host}{tail}"))
}

// ------------------------------------------------------------------ network

fn unreachable(message: impl Into<String>) -> String {
    format!("linkfixes.Unreachable: {}", message.into())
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

fn py_str(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(true)) => "True".to_string(),
        Some(Value::Bool(false)) => "False".to_string(),
        Some(Value::Number(number)) => number.to_string(),
        Some(other) => other.to_string(),
    }
}

fn error_sentence(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body).trim().to_string();
    let payload: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => return text.chars().take(160).collect(),
    };
    if let Value::Object(map) = payload {
        let message = py_str(map.get("message"));
        let value = py_str(map.get("value"));
        if !message.trim().is_empty() {
            return message.trim().chars().take(200).collect();
        }
        if !value.trim().is_empty() {
            return value.trim().chars().take(200).collect();
        }
    }
    text.chars().take(160).collect()
}

/// Port of `_get` (`linkfixes.py:403`).
#[allow(clippy::type_complexity)]
pub fn get(url: &str, timeout: i64) -> Result<(i64, Vec<u8>, Vec<(String, String)>), String> {
    let headers = vec![("User-Agent".to_string(), USER_AGENT.to_string())];
    let response = http_get(url, &headers, timeout)
        .map_err(|error| unreachable(format!("{url} -> {error}")))?;
    if response.status >= 400 {
        let detail = error_sentence(&response.body);
        return Err(unreachable(format!(
            "{url} -> HTTP {}{}",
            response.status,
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        )));
    }
    Ok((response.status, response.body, response.headers))
}

fn source_title(source: &str) -> String {
    match source {
        SOURCE_HVAUTO => "HVAuto".to_string(),
        SOURCE_CRAK => "CrakFiles".to_string(),
        other => other.to_string(),
    }
}

/// Port of `listings` (`linkfixes.py:445`).
pub fn listings(source: &str) -> Result<Value, String> {
    if source != SOURCE_HVAUTO && source != SOURCE_CRAK {
        return Err(unreachable(format!(
            "{} is not a source here. It is 'hvauto' or 'crakfiles'.",
            py_repr(source)
        )));
    }
    let url = source_url(source);
    let (_status, body, _headers) = get(url, TIMEOUT)?;
    let bytes = body.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&body);
    let text = match String::from_utf8(bytes.to_vec()) {
        Ok(text) => text,
        Err(error) => {
            let head = String::from_utf8_lossy(&body[..body.len().min(120)]).into_owned();
            return Err(unreachable(format!(
                "{url} did not come back as JSON ({error}): {head}. Refusing rather than reporting an empty catalogue. Nothing has been written."
            )));
        }
    };
    let payload: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(error) => {
            let head = String::from_utf8_lossy(&body[..body.len().min(120)]).into_owned();
            return Err(unreachable(format!(
                "{url} did not come back as JSON ({error}): {head}. Refusing rather than reporting an empty catalogue. Nothing has been written."
            )));
        }
    };
    parse(source.to_string(), payload)
}

fn fold_title(text: &str) -> String {
    const INVISIBLE: [char; 16] = [
        '\u{00a0}', '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}', '\u{2004}', '\u{2005}',
        '\u{2006}', '\u{2007}', '\u{2008}', '\u{2009}', '\u{200a}', '\u{202f}', '\u{205f}',
        '\u{3000}', '\u{200b}',
    ];
    const DECORATION: [char; 3] = ['\u{00ae}', '\u{2122}', '\u{00a9}'];
    let mut folded = text.to_string();
    for ch in INVISIBLE {
        folded = folded.replace(ch, " ");
    }
    for ch in DECORATION {
        folded = folded.replace(ch, "");
    }
    let collapsed = folded.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.to_lowercase()
}

/// Port of `for_name` (`linkfixes.py:468`).
pub fn for_name(source: &str, name: &str) -> Result<Vec<Value>, String> {
    let wanted = fold_title(name);
    if wanted.is_empty() {
        return Err(unreachable("no title was given to look up."));
    }
    let catalogue = listings(source)?;
    let entries = catalogue_entries(&catalogue);
    let found: Vec<Value> = entries
        .iter()
        .filter(|entry| fold_title(&entry_name(entry)) == wanted)
        .cloned()
        .collect();
    if found.is_empty() {
        return Err(unreachable(format!(
            "{} has no entry titled {}; it lists {} game(s). That is the answer 'not in this catalogue', not a failure -- and the match is exact, so a punctuation difference counts as a different title.",
            source_title(source),
            py_repr(name.trim()),
            entries.len()
        )));
    }
    Ok(found)
}

/// Port of `for_buildid` (`linkfixes.py:501`).
pub fn for_buildid(source: &str, buildid: &str) -> Result<Vec<Value>, String> {
    let wanted = buildid.trim().to_string();
    if !valid_buildid(&wanted) {
        return Err(unreachable(format!(
            "{} is not a build id. A build id is a number, and an app id is a different number about a different thing -- this command does not guess which was meant.",
            py_repr(buildid)
        )));
    }
    let catalogue = listings(source)?;
    let entries = catalogue_entries(&catalogue);
    let found: Vec<Value> = entries
        .iter()
        .filter(|entry| entry_buildid(entry) == wanted)
        .cloned()
        .collect();
    if found.is_empty() {
        return Err(unreachable(format!(
            "{} lists no entry for build {wanted}; it lists {} game(s).",
            source_title(source),
            entries.len()
        )));
    }
    Ok(found)
}

fn fix_attr_map(fix: &Value) -> Result<Map<String, Value>, String> {
    let attrs = marker_attrs(fix, "LinkFix", "host")?;
    Ok(attrs.clone())
}

/// `LinkFix.refusal`.
pub fn refusal(fix: &Value) -> String {
    let Ok(attrs) = fix_attr_map(fix) else {
        return String::new();
    };
    let source = fix_string(&attrs, "source");
    let filename = fix_string(&attrs, "filename");
    let host = fix_host(&attrs).unwrap_or_default();
    if filename.is_empty() {
        let title = source_title(&source);
        let shown_host = if host.is_empty() {
            "a host".to_string()
        } else {
            host
        };
        return format!(
            "{title} sends no file name for this entry, so the archive's format is unknown until it is downloaded -- and it sits on {shown_host}."
        );
    }
    let extension = fix_extension(&attrs).unwrap_or_default();
    if extension != ".zip" {
        let shown = if extension.is_empty() {
            "unknown".to_string()
        } else {
            extension
        };
        return format!(
            "{filename} is a {shown} archive and `zaku fixapply` reads a zip. Unpack it yourself and pass the result with --from."
        );
    }
    String::new()
}

/// `LinkFix.applicable`.
pub fn applicable(fix: &Value) -> bool {
    fix_attr_map(fix)
        .map(|attrs| fix_extension(&attrs).unwrap_or_default() == ".zip")
        .unwrap_or(false)
}

/// Port of `fetch` (`linkfixes.py:554`). Returns `(path, bytes, members)`.
pub fn fetch_report(
    fix: &Value,
    dest: &str,
    dry_run: bool,
    dest_is_dir: bool,
) -> Result<(String, usize, usize), String> {
    let reason = refusal(fix);
    if !reason.is_empty() {
        return Err(unreachable(format!("{reason} Nothing has been written.")));
    }
    let target = file_url(fix.clone())?;
    let attrs = fix_attr_map(fix)?;
    let filename = fix_string(&attrs, "filename");
    let fix_name = fix_string(&attrs, "name");
    let fix_url = fix_string(&attrs, "url");
    let expanded = expand_user(dest);
    let out = if dest_is_dir
        || std::path::Path::new(&expanded).is_dir()
        || dest.ends_with('/')
        || dest.ends_with('\\')
    {
        let name = if filename.is_empty() {
            "fix.zip".to_string()
        } else {
            filename.clone()
        };
        std::path::Path::new(&expanded)
            .join(name)
            .to_string_lossy()
            .to_string()
    } else {
        expanded
    };
    if dry_run {
        return Ok((out, 0, 0));
    }
    let info_url = format!("{target}/info");
    let (_status, raw_info, _headers) = get(&info_url, TIMEOUT)?;
    let info_text = String::from_utf8(raw_info.clone()).map_err(|error| {
        unreachable(format!(
            "{info_url} did not come back as JSON ({error}). pixeldrain's info is what the archive is verified against, so an archive fetched without it would be unverified. Nothing has been written."
        ))
    })?;
    let info: Value = serde_json::from_str(&info_text).map_err(|error| {
        unreachable(format!(
            "{info_url} did not come back as JSON ({error}). pixeldrain's info is what the archive is verified against, so an archive fetched without it would be unverified. Nothing has been written."
        ))
    })?;
    let info_map = info.as_object().cloned().unwrap_or_default();
    if !info_text_starts_ok(&info) {
        return Err(unreachable(format!(
            "{info_url} did not describe the file ({info_text}). Nothing has been written."
        )));
    }
    let labelled = if filename.is_empty() {
        fix_name.clone()
    } else {
        filename.clone()
    };
    let availability = py_str(info_map.get("availability"));
    let availability = availability.trim().to_string();
    let can_download_false = matches!(info_map.get("can_download"), Some(Value::Bool(false)));
    if !availability.is_empty() || can_download_false {
        let message = py_str(info_map.get("availability_message"));
        let message = message.trim();
        let reason = if message.is_empty() {
            "the host gives no reason"
        } else {
            message
        };
        let shown = if availability.is_empty() {
            "can_download=false".to_string()
        } else {
            availability
        };
        return Err(unreachable(format!(
            "{labelled} is the right archive and pixeldrain will not serve it: {shown} -- {reason}. Nothing has been written, and nothing was downloaded: this was refused before the request. Open {fix_url} in a browser, or try another source."
        )));
    }
    let declared = match info_map.get("size") {
        Some(Value::Number(number)) => number.as_i64(),
        _ => None,
    };
    let wanted_hash = py_str(info_map.get("hash_sha256")).trim().to_lowercase();
    if let Some(parent) = std::path::Path::new(&out).parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| unreachable(error.to_string()))?;
    }
    let (_status2, body, _headers2) = get(&target, TIMEOUT)?;
    if let Some(declared) = declared
        && declared >= 0
        && body.len() as i64 != declared
    {
        return Err(unreachable(format!(
            "{labelled}: pixeldrain lists {declared} bytes and sent {}. Refusing to write a partial archive -- a truncated fix is a half-patched game. Nothing has been written.",
            body.len()
        )));
    }
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(&body);
    let got = format!("{:x}", hasher.finalize());
    if !wanted_hash.is_empty() && got != wanted_hash {
        return Err(unreachable(format!(
            "{labelled}: pixeldrain publishes sha256 {wanted_hash} and the body hashes to {got}. Refusing to write an archive that is not the one the catalogue pointed at. Nothing has been written."
        )));
    }
    if body.len() < 4 || body[..4] != ZIP_MAGIC {
        let start = &body[..body.len().min(4)];
        let head = String::from_utf8_lossy(&body[..body.len().min(120)]).into_owned();
        return Err(unreachable(format!(
            "{labelled} did not arrive as a zip archive (it starts {}, not {}): {head}. Nothing has been written.",
            bytes_repr(start),
            bytes_repr(&ZIP_MAGIC)
        )));
    }
    let archive = zip::ZipArchive::new(std::io::Cursor::new(body.clone())).map_err(|error| {
        unreachable(format!(
            "{labelled} is not a readable zip ({error}). Nothing has been written."
        ))
    })?;
    let members = archive.len();
    std::fs::write(&out, &body).map_err(|error| unreachable(error.to_string()))?;
    Ok((out, body.len(), members))
}

fn info_text_starts_ok(info: &Value) -> bool {
    info.as_object()
        .map(|map| truthy(map.get("success")))
        .unwrap_or(false)
}

/// Port of `fetch` (`linkfixes.py:554`).
pub fn fetch(fix: &Value, dest: &str, dry_run: bool, dest_is_dir: bool) -> Result<String, String> {
    fetch_report(fix, dest, dry_run, dest_is_dir).map(|(path, _, _)| path)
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

fn entry_attrs(entry: &Value) -> Option<&Map<String, Value>> {
    marker_attrs(entry, "Entry", "name").ok()
}

pub fn entry_name(entry: &Value) -> String {
    entry_attrs(entry)
        .map(|attrs| fix_string(attrs, "name"))
        .unwrap_or_default()
}

pub fn entry_buildid(entry: &Value) -> String {
    entry_attrs(entry)
        .map(|attrs| fix_string(attrs, "buildid"))
        .unwrap_or_default()
}

pub fn entry_fixes(entry: &Value) -> Vec<Value> {
    entry_attrs(entry)
        .and_then(|attrs| attrs.get("fixes"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// `LinkFix.to_dict`.
pub fn fix_to_dict(fix: &Value) -> Value {
    let attrs = fix_attr_map(fix).unwrap_or_default();
    let list = |key: &str| -> Vec<Value> {
        attrs
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    json!({
        "source": fix_string(&attrs, "source"),
        "name": fix_string(&attrs, "name"),
        "buildid": fix_string(&attrs, "buildid"),
        "url": fix_string(&attrs, "url"),
        "filename": fix_string(&attrs, "filename"),
        "size": fix_string(&attrs, "size_text"),
        "badges": list("badges"),
        "host": fix_host(&attrs).unwrap_or_default(),
        "applicable": applicable(fix),
        "refusal": refusal(fix),
        "source_crack": list("source_crack"),
        "original_download": list("original_download"),
    })
}

/// `Entry.to_dict`.
pub fn entry_to_dict(entry: &Value) -> Value {
    let fixes = entry_fixes(entry);
    json!({
        "name": entry_name(entry),
        "buildid": entry_buildid(entry),
        "fix_count": fixes.len(),
        "fixes": fixes.iter().map(fix_to_dict).collect::<Vec<_>>(),
    })
}

pub fn catalogue_entries(catalogue: &Value) -> Vec<Value> {
    marker_attrs(catalogue, "Catalogue", "entries")
        .ok()
        .and_then(|attrs| attrs.get("entries"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// `Catalogue.to_dict`.
pub fn catalogue_to_dict(catalogue: &Value) -> Value {
    let entries = catalogue_entries(catalogue);
    let fixes: Vec<Value> = entries.iter().flat_map(entry_fixes).collect();
    let applicable_count = fixes.iter().filter(|fix| applicable(fix)).count();
    let source = marker_attrs(catalogue, "Catalogue", "entries")
        .ok()
        .map(|attrs| fix_string(attrs, "source"))
        .unwrap_or_default();
    json!({
        "source": source,
        "title": source_title(&source),
        "games": entries.len(),
        "fixes": fixes.len(),
        "applicable": applicable_count,
        "entries": entries.iter().map(entry_to_dict).collect::<Vec<_>>(),
    })
}

pub fn fix_string_field(fix: &Value, key: &str) -> String {
    fix_attr_map(fix)
        .map(|attrs| fix_string(&attrs, key))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn offline_get_and_unfetchable_links() {
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_fake = seen.clone();
        set_http(Box::new(move |url, _headers, _timeout| {
            seen_fake.lock().unwrap().push(url.to_string());
            Ok(HttpResponse {
                status: 200,
                body: b"file-bytes".to_vec(),
                headers: vec![(
                    "content-type".to_string(),
                    "application/octet-stream".to_string(),
                )],
            })
        }));

        let (status, body, headers) = get("https://pixeldrain.com/api/file/abc", 5).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"file-bytes");
        assert!(headers.iter().any(|(k, _)| k == "content-type"));
        assert_eq!(
            seen.lock().unwrap()[0],
            "https://pixeldrain.com/api/file/abc"
        );

        let fix = serde_json::json!({
            "$object": "LinkFix",
            "attrs": {
                "source": "crakfiles",
                "name": "Example Fix",
                "buildid": "123",
                "url": "https://mega.nz/file/abc",
                "filename": "Example.zip",
                "size_text": "1 MB",
                "badges": [],
                "source_crack": "",
                "original_download": ""
            }
        });
        let err = file_url(fix).unwrap_err();
        assert!(err.starts_with("linkfixes.NotFetchable:"), "{err}");
        assert!(err.contains("no reader for"), "{err}");
    }
}
