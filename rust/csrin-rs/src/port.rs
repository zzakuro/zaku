//! The Rust port of `csrin.py`: URL builders, page readers and decoding.
//!
//! The HTTP opener, cookie handling and the functions that fetch pages stay in Python. Python's
//! standard-library URL/codec/HTML helpers are supplied by the generated module through callbacks
//! so their exact behavior is preserved.

#![forbid(unsafe_code)]

use regex::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const BASE: &str = "https://cs.rin.ru/forum";
const LOGIN_PHRASES: [&str; 5] = [
    "you must be logged in",
    "you need to be logged in",
    "you are not authorised",
    "not authorised to read this forum",
    "information\n\n  you are not logged in",
];
const IGNORED_PATHS: [&str; 9] = [
    "/ucp.php",
    "/memberlist.php",
    "/posting.php",
    "/search.php",
    "/mcp.php",
    "/report.php",
    "/faq.php",
    "/viewonline.php",
    "/download/file.php?mode=view",
];

#[derive(Debug, Clone)]
pub struct UrlParts {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub query: String,
}

type DecodeFn = fn(&[u8], &str, bool) -> Result<Option<String>, String>;
type MapFn = fn(&str) -> String;
type BoolFn = fn(&str) -> bool;
type IntFn = fn(&str) -> Result<i64, String>;
type UrlEncodeFn = fn(&[(String, String)]) -> Result<String, String>;
type JoinFn = fn(&str, &str) -> String;
type UrlSplitFn = fn(&str) -> Result<UrlParts, String>;
type ParseQslFn = fn(&str, bool) -> Result<Vec<(String, String)>, String>;
type UrlUnsplitFn = fn(&str, &str, &str, &str) -> Result<String, String>;

static DECODE_HELPER: OnceLock<DecodeFn> = OnceLock::new();
static LOWER_HELPER: OnceLock<MapFn> = OnceLock::new();
static UNESCAPE_HELPER: OnceLock<MapFn> = OnceLock::new();
static COLLAPSE_HELPER: OnceLock<MapFn> = OnceLock::new();
static STR_JSON_HELPER: OnceLock<MapFn> = OnceLock::new();
static ISDIGIT_HELPER: OnceLock<BoolFn> = OnceLock::new();
static INT_HELPER: OnceLock<IntFn> = OnceLock::new();
static STRIP_NONDIGITS_HELPER: OnceLock<MapFn> = OnceLock::new();
static URLENCODE_HELPER: OnceLock<UrlEncodeFn> = OnceLock::new();
static URLJOIN_HELPER: OnceLock<JoinFn> = OnceLock::new();
static URLSPLIT_HELPER: OnceLock<UrlSplitFn> = OnceLock::new();
static PARSE_QSL_HELPER: OnceLock<ParseQslFn> = OnceLock::new();
static URLUNSPLIT_HELPER: OnceLock<UrlUnsplitFn> = OnceLock::new();

/// Install the Python standard-library helpers used by the URL, HTML and text helpers.
pub fn set_python_helpers(
    decode: DecodeFn,
    lower: MapFn,
    unescape: MapFn,
    collapse: MapFn,
    str_json: MapFn,
    isdigit: BoolFn,
    parse_int: IntFn,
    strip_nondigits: MapFn,
    urlencode: UrlEncodeFn,
    urljoin: JoinFn,
    urlsplit: UrlSplitFn,
    parse_qsl: ParseQslFn,
    urlunsplit: UrlUnsplitFn,
) {
    let _ = DECODE_HELPER.set(decode);
    let _ = LOWER_HELPER.set(lower);
    let _ = UNESCAPE_HELPER.set(unescape);
    let _ = COLLAPSE_HELPER.set(collapse);
    let _ = STR_JSON_HELPER.set(str_json);
    let _ = ISDIGIT_HELPER.set(isdigit);
    let _ = INT_HELPER.set(parse_int);
    let _ = STRIP_NONDIGITS_HELPER.set(strip_nondigits);
    let _ = URLENCODE_HELPER.set(urlencode);
    let _ = URLJOIN_HELPER.set(urljoin);
    let _ = URLSPLIT_HELPER.set(urlsplit);
    let _ = PARSE_QSL_HELPER.set(parse_qsl);
    let _ = URLUNSPLIT_HELPER.set(urlunsplit);
}

fn lower(text: &str) -> String {
    LOWER_HELPER
        .get()
        .map_or_else(|| text.to_lowercase(), |helper| helper(text))
}

fn is_py_space(ch: char) -> bool {
    ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch)
}

fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

const CP1251_HIGH: [u16; 128] = [
    0x0402, 0x0403, 0x201A, 0x0453, 0x201E, 0x2026, 0x2020, 0x2021, 0x20AC, 0x2030, 0x0409, 0x2039,
    0x040A, 0x040C, 0x040B, 0x040F, 0x0452, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x0098, 0x2122, 0x0459, 0x203A, 0x045A, 0x045C, 0x045B, 0x045F, 0x00A0, 0x040E, 0x045E, 0x0408,
    0x00A4, 0x0490, 0x00A6, 0x00A7, 0x0401, 0x00A9, 0x0404, 0x00AB, 0x00AC, 0x00AD, 0x00AE, 0x0407,
    0x00B0, 0x00B1, 0x0406, 0x0456, 0x0491, 0x00B5, 0x00B6, 0x00B7, 0x0451, 0x2116, 0x0454, 0x00BB,
    0x0458, 0x0405, 0x0455, 0x0457, 0x0410, 0x0411, 0x0412, 0x0413, 0x0414, 0x0415, 0x0416, 0x0417,
    0x0418, 0x0419, 0x041A, 0x041B, 0x041C, 0x041D, 0x041E, 0x041F, 0x0420, 0x0421, 0x0422, 0x0423,
    0x0424, 0x0425, 0x0426, 0x0427, 0x0428, 0x0429, 0x042A, 0x042B, 0x042C, 0x042D, 0x042E, 0x042F,
    0x0430, 0x0431, 0x0432, 0x0433, 0x0434, 0x0435, 0x0436, 0x0437, 0x0438, 0x0439, 0x043A, 0x043B,
    0x043C, 0x043D, 0x043E, 0x043F, 0x0440, 0x0441, 0x0442, 0x0443, 0x0444, 0x0445, 0x0446, 0x0447,
    0x0448, 0x0449, 0x044A, 0x044B, 0x044C, 0x044D, 0x044E, 0x044F,
];

pub(crate) fn cp1251_decode(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len());
    for &byte in raw {
        if byte < 0x80 {
            out.push(byte as char);
        } else {
            let code = CP1251_HIGH[(byte - 0x80) as usize];
            out.push(char::from_u32(u32::from(code)).unwrap_or('\u{fffd}'));
        }
    }
    out
}

fn is_cp1251(encoding: &str) -> bool {
    matches!(
        encoding.to_ascii_lowercase().as_str(),
        "cp1251" | "windows-1251" | "windows_1251" | "windows1251"
    )
}

fn decode_once(raw: &[u8], encoding: &str, replace: bool) -> Result<Option<String>, String> {
    if let Some(helper) = DECODE_HELPER.get() {
        return helper(raw, encoding, replace);
    }
    if encoding.eq_ignore_ascii_case("utf-8") || encoding.eq_ignore_ascii_case("utf8") {
        return match String::from_utf8(raw.to_vec()) {
            Ok(text) => Ok(Some(text)),
            Err(_) if replace => Ok(Some(String::from_utf8_lossy(raw).into_owned())),
            Err(_) => Ok(None),
        };
    }
    if is_cp1251(encoding) {
        return Ok(Some(cp1251_decode(raw)));
    }
    Ok(None)
}

fn html_unescape_fallback(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let Some(end) = tail.find(';').filter(|end| *end <= 12) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let replacement = if let Some(digits) = entity
            .strip_prefix("#x")
            .or_else(|| entity.strip_prefix("#X"))
        {
            u32::from_str_radix(digits, 16)
                .ok()
                .and_then(char::from_u32)
        } else if let Some(digits) = entity.strip_prefix('#') {
            digits.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                "copy" => Some('\u{a9}'),
                "reg" => Some('\u{ae}'),
                "hellip" => Some('\u{2026}'),
                "ndash" => Some('\u{2013}'),
                "mdash" => Some('\u{2014}'),
                "laquo" => Some('\u{ab}'),
                "raquo" => Some('\u{bb}'),
                "#x27" => Some('\''),
                _ => None,
            }
        };
        if let Some(ch) = replacement {
            out.push(ch);
            rest = &tail[end + 1..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn html_unescape(text: &str) -> String {
    UNESCAPE_HELPER
        .get()
        .map_or_else(|| html_unescape_fallback(text), |helper| helper(text))
}

fn collapse_space(text: &str) -> String {
    COLLAPSE_HELPER.get().map_or_else(
        || text.split_whitespace().collect::<Vec<_>>().join(" "),
        |helper| helper(text),
    )
}

fn py_str_json(json_text: &str) -> String {
    STR_JSON_HELPER
        .get()
        .map_or_else(|| fallback_str_json(json_text), |helper| helper(json_text))
}

fn fallback_str_json(json_text: &str) -> String {
    let Ok(value) = serde_json::from_str::<Value>(json_text) else {
        return json_text.to_string();
    };
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(flag) => {
            if flag {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::String(text) => text,
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

fn is_digit(text: &str) -> bool {
    ISDIGIT_HELPER.get().map_or_else(
        || !text.is_empty() && text.chars().all(|ch| ch.is_ascii_digit()),
        |helper| helper(text),
    )
}

fn parse_int(text: &str) -> Result<i64, String> {
    if let Some(helper) = INT_HELPER.get() {
        return helper(text);
    }
    text.parse::<i64>()
        .map_err(|_| format!("ValueError: invalid literal for int() with base 10: {text:?}"))
}

fn strip_nondigits(text: &str) -> String {
    STRIP_NONDIGITS_HELPER.get().map_or_else(
        || text.chars().filter(|ch| ch.is_ascii_digit()).collect(),
        |helper| helper(text),
    )
}

fn quote_plus_fallback(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        let ch = *byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-' | '~') {
            out.push(ch);
        } else if ch == ' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn unquote_plus_fallback(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut raw = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                raw.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                if let Some(byte) = hex.and_then(|digits| u8::from_str_radix(digits, 16).ok()) {
                    raw.push(byte);
                    index += 3;
                } else {
                    raw.push(bytes[index]);
                    index += 1;
                }
            }
            byte => {
                raw.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&raw).into_owned()
}

fn url_encode(pairs: &[(String, String)]) -> Result<String, String> {
    if let Some(helper) = URLENCODE_HELPER.get() {
        return helper(pairs);
    }
    Ok(pairs
        .iter()
        .map(|(key, value)| {
            format!(
                "{}={}",
                quote_plus_fallback(key),
                quote_plus_fallback(value)
            )
        })
        .collect::<Vec<_>>()
        .join("&"))
}

fn url_join(base: &str, href: &str) -> String {
    if let Some(helper) = URLJOIN_HELPER.get() {
        return helper(base, href);
    }
    if href.contains("://") || base.is_empty() {
        return href.to_string();
    }
    if href.starts_with("//") {
        let scheme = base.split_once("://").map_or("https", |(before, _)| before);
        return format!("{scheme}:{href}");
    }
    if href.starts_with('/') {
        let origin = base.split_once("://").map_or(base, |(scheme, rest)| {
            let host = rest.split_once('/').map_or(rest, |(host, _)| host);
            &base[..scheme.len() + 3 + host.len()]
        });
        return format!("{origin}{href}");
    }
    let dir = base.rfind('/').map_or(base, |index| &base[..=index]);
    format!("{dir}{href}")
}

fn url_split(url: &str) -> Result<UrlParts, String> {
    if let Some(helper) = URLSPLIT_HELPER.get() {
        return helper(url);
    }
    let (without_fragment, _) = url.split_once('#').unwrap_or((url, ""));
    let (without_query, query) = without_fragment
        .split_once('?')
        .unwrap_or((without_fragment, ""));
    let (scheme, rest) = without_query
        .split_once("://")
        .map_or(("", without_query), |(scheme, rest)| (scheme, rest));
    let (netloc, path) = if scheme.is_empty() {
        ("", rest)
    } else {
        rest.split_once('/')
            .map_or((rest, ""), |(host, tail)| (host, tail))
    };
    let path = if scheme.is_empty() {
        path.to_string()
    } else if no_path_marker(without_query) {
        String::new()
    } else {
        format!("/{path}")
    };
    Ok(UrlParts {
        scheme: scheme.to_string(),
        netloc: netloc.to_string(),
        path,
        query: query.to_string(),
    })
}

fn no_path_marker(url: &str) -> bool {
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    !after_scheme.contains('/')
}

fn parse_qsl(query: &str, keep_blank: bool) -> Result<Vec<(String, String)>, String> {
    if let Some(helper) = PARSE_QSL_HELPER.get() {
        return helper(query, keep_blank);
    }
    let mut out = Vec::new();
    for field in query.split('&') {
        if field.is_empty() {
            continue;
        }
        let (name, value) = field.split_once('=').unwrap_or((field, ""));
        if !keep_blank && value.is_empty() {
            continue;
        }
        out.push((unquote_plus_fallback(name), unquote_plus_fallback(value)));
    }
    Ok(out)
}

fn parse_qs(query: &str) -> Result<HashMap<String, Vec<String>>, String> {
    let pairs = parse_qsl(query, false)?;
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (key, value) in pairs {
        out.entry(key).or_default().push(value);
    }
    Ok(out)
}

fn url_unsplit(scheme: &str, netloc: &str, path: &str, query: &str) -> Result<String, String> {
    if let Some(helper) = URLUNSPLIT_HELPER.get() {
        return helper(scheme, netloc, path, query);
    }
    let mut out = String::new();
    if !scheme.is_empty() {
        out.push_str(scheme);
        out.push(':');
    }
    if !netloc.is_empty() || (!scheme.is_empty() && path.starts_with("//")) {
        out.push_str("//");
        out.push_str(netloc);
    }
    out.push_str(path);
    if !query.is_empty() {
        out.push('?');
        out.push_str(query);
    }
    Ok(out)
}

fn compile(pattern: &str) -> Result<Regex, String> {
    Regex::new(pattern).map_err(|error| format!("re.error: {error}"))
}

fn object_value(class: &str, attrs: Value) -> Value {
    json!({"$object": class, "attrs": attrs})
}

fn tuple_value(items: Vec<Value>) -> Value {
    json!({"$tuple": items})
}

fn absolute_with(href: &str, base: &str) -> Result<String, String> {
    let joined = url_join(base, py_strip(href));
    let parts = url_split(&joined)?;
    let kept: Vec<(String, String)> = parse_qsl(&parts.query, true)?
        .into_iter()
        .filter(|(key, _)| lower(key) != "sid")
        .collect();
    let encoded = url_encode(&kept)?;
    url_unsplit(&parts.scheme, &parts.netloc, &parts.path, &encoded)
}

fn default_base() -> String {
    format!("{BASE}/")
}

fn page_base(page_url: Option<String>) -> String {
    page_url.unwrap_or_default()
}

/// Port of `forum_url` (`csrin.py:162`).
pub fn forum_url(forum_id: String, page: i64) -> Result<String, String> {
    let mut query: Vec<(String, String)> = Vec::new();
    if !forum_id.is_empty() {
        query.push(("f".to_string(), forum_id));
    }
    if page != 0 {
        query.push(("start".to_string(), (i128::from(page) * 25).to_string()));
    }
    let tail = if query.is_empty() {
        String::new()
    } else {
        format!("?{}", url_encode(&query)?)
    };
    Ok(format!("{BASE}/viewforum.php{tail}"))
}

/// Port of `search_url` (`csrin.py:173`).
pub fn search_url(term: String, forum_id: String, page: i64) -> Result<String, String> {
    let mut query: Vec<(String, String)> = vec![
        ("keywords".to_string(), term),
        ("terms".to_string(), "all".to_string()),
        ("sf".to_string(), "titleonly".to_string()),
        ("sr".to_string(), "topics".to_string()),
        ("sk".to_string(), "t".to_string()),
        ("sd".to_string(), "d".to_string()),
        ("st".to_string(), "0".to_string()),
    ];
    if !forum_id.is_empty() {
        query.push(("fid[]".to_string(), forum_id));
    }
    if page != 0 {
        query.push(("start".to_string(), (i128::from(page) * 25).to_string()));
    }
    let encoded = url_encode(&query)?;
    Ok(format!("{BASE}/search.php?{encoded}"))
}

/// Port of `topic_url` (`csrin.py:196`).
pub fn topic_url(topic_id: serde_json::Value, start: i64) -> Result<String, String> {
    let json_text =
        serde_json::to_string(&topic_id).map_err(|error| format!("TypeError: {error}"))?;
    let topic_text = py_str_json(&json_text);
    let mut query: Vec<(String, String)> = vec![("t".to_string(), topic_text)];
    if start != 0 {
        query.push(("start".to_string(), start.to_string()));
    }
    let encoded = url_encode(&query)?;
    Ok(format!("{BASE}/viewtopic.php?{encoded}"))
}

/// Port of `absolute` (`csrin.py:204`).
pub fn absolute(href: String, page_url: Option<String>) -> Result<String, String> {
    let base = page_base(page_url);
    absolute_with(&href, &base)
}

/// Port of `topic_id_of` (`csrin.py:221`).
pub fn topic_id_of(url: String) -> Result<String, String> {
    let text = py_strip(&url);
    if is_digit(text) {
        return Ok(text.to_string());
    }
    let parts = url_split(text)?;
    let query = parse_qs(&parts.query)?;
    let found = query
        .get("t")
        .and_then(|values| values.first())
        .cloned()
        .unwrap_or_default();
    if is_digit(&found) {
        Ok(found)
    } else {
        Ok(String::new())
    }
}

fn text_of_html(html: &str) -> Result<String, String> {
    let tags = compile(r"<[^>]+>")?;
    let stripped = tags.replace_all(html, " ");
    let unescaped = html_unescape(&stripped);
    Ok(collapse_space(&unescaped))
}

/// Port of `text_of` (`csrin.py:245`).
pub fn text_of(html: String) -> Result<String, String> {
    text_of_html(&html)
}

fn anchors_inner(html: &str) -> Result<Vec<(String, String, String)>, String> {
    let anchor_re = compile(r"(?is)<a\b([^>]*)>(.*?)</a>")?;
    let href_re = compile(r#"(?i)href\s*=\s*"([^"]*)""#)?;
    let class_re = compile(r#"(?i)class\s*=\s*"([^"]*)""#)?;
    let mut out = Vec::new();
    for caps in anchor_re.captures_iter(html) {
        let (Some(attrs), Some(body)) = (caps.get(1), caps.get(2)) else {
            continue;
        };
        let attrs = attrs.as_str();
        let Some(href_match) = href_re.captures(attrs) else {
            continue;
        };
        let href = href_match
            .get(1)
            .map_or_else(String::new, |item| item.as_str().to_string());
        let klass = class_re
            .captures(attrs)
            .and_then(|item| item.get(1))
            .map_or_else(String::new, |item| lower(item.as_str()));
        let body_text = text_of_html(body.as_str())?;
        out.push((href, body_text, klass));
    }
    Ok(out)
}

/// Port of `anchors` (`csrin.py:251`).
pub fn anchors(html: String) -> Result<Vec<serde_json::Value>, String> {
    Ok(anchors_inner(&html)?
        .into_iter()
        .map(|(href, text, klass)| {
            tuple_value(vec![
                Value::String(href),
                Value::String(text),
                Value::String(klass),
            ])
        })
        .collect())
}

fn count_in_block(block: &str, which: &str) -> Result<i64, String> {
    let count_re = compile(r#"(?i)class="[^"]*(posts|views)[^"]*"[^>]*>\s*([\d.,]+)"#)?;
    for caps in count_re.captures_iter(block) {
        let (Some(kind), Some(value)) = (caps.get(1), caps.get(2)) else {
            continue;
        };
        if lower(kind.as_str()) == which {
            let digits = strip_nondigits(value.as_str());
            if digits.is_empty() {
                return Ok(0);
            }
            return parse_int(&digits);
        }
    }
    Ok(0)
}

fn forum_of(url: &str) -> Result<String, String> {
    let parts = url_split(url)?;
    let query = parse_qs(&parts.query)?;
    Ok(query
        .get("f")
        .and_then(|values| values.first())
        .cloned()
        .unwrap_or_default())
}

/// Port of `topic_rows` (`csrin.py:278`).
pub fn topic_rows(
    html: String,
    page_url: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    let base = page_base(page_url);
    let row_re = compile(r#"(?is)<dl\b[^>]*class="[^"]*row-item[^"]*"[^>]*>(.*?)</dl>"#)?;
    let mut found: Vec<(String, Value)> = Vec::new();
    for caps in row_re.captures_iter(&html) {
        let Some(block) = caps.get(1).map(|item| item.as_str()) else {
            continue;
        };
        let block_anchors = anchors_inner(block)?;
        let Some((href, label, _)) = block_anchors
            .into_iter()
            .find(|(_, _, klass)| klass.contains("topictitle"))
        else {
            continue;
        };
        let url = absolute_with(&href, &base)?;
        let topic_id = topic_id_of(url.clone())?;
        if topic_id.is_empty() {
            continue;
        }
        let replies = count_in_block(block, "posts")?;
        let views = count_in_block(block, "views")?;
        let topic = object_value(
            "Topic",
            json!({
                "topic_id": topic_id,
                "title": py_strip(&label),
                "url": url,
                "replies": replies,
                "views": views,
                "forum_id": forum_of(&url)?,
            }),
        );
        if let Some(existing) = found.iter_mut().find(|(id, _)| id == &topic_id) {
            existing.1 = topic;
        } else {
            found.push((topic_id, topic));
        }
    }
    for (href, label, klass) in anchors_inner(&html)? {
        if !klass.contains("topictitle") {
            continue;
        }
        let url = absolute_with(&href, &base)?;
        let topic_id = topic_id_of(url.clone())?;
        if !topic_id.is_empty() && !found.iter().any(|(id, _)| id == &topic_id) {
            let topic = object_value(
                "Topic",
                json!({
                    "topic_id": topic_id,
                    "title": py_strip(&label),
                    "url": url,
                    "replies": 0,
                    "views": 0,
                    "forum_id": forum_of(&url)?,
                }),
            );
            found.push((topic_id, topic));
        }
    }
    Ok(found.into_iter().map(|(_, item)| item).collect())
}

/// Port of `thread_title` (`csrin.py:313`).
pub fn thread_title(html: String) -> Result<String, String> {
    let title_re = compile(r"(?is)<h2\b[^>]*>(.*?)</h2>")?;
    match title_re.captures(&html) {
        Some(caps) => match caps.get(1) {
            Some(inner) => text_of_html(inner.as_str()),
            None => Ok(String::new()),
        },
        None => Ok(String::new()),
    }
}

fn post_at(html: &str, byte_index: usize) -> Result<String, String> {
    let post_re = compile(r#"(?i)id="p(\d+)""#)?;
    let mut last = String::new();
    for caps in post_re.captures_iter(html) {
        let Some(whole) = caps.get(0) else {
            continue;
        };
        if whole.start() >= byte_index {
            break;
        }
        if let Some(digits) = caps.get(1) {
            last = digits.as_str().to_string();
        }
    }
    Ok(last)
}

/// Port of `downloads_of` (`csrin.py:332`).
pub fn downloads_of(
    html: String,
    page_url: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    let base = page_base(page_url);
    let anchor_re = compile(r"(?is)<a\b([^>]*)>(.*?)</a>")?;
    let href_re = compile(r#"(?i)href\s*=\s*"([^"]*)""#)?;
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for caps in anchor_re.captures_iter(&html) {
        let (Some(attrs), Some(body)) = (caps.get(1), caps.get(2)) else {
            continue;
        };
        let Some(href_match) = href_re.captures(attrs.as_str()) else {
            continue;
        };
        let href = href_match
            .get(1)
            .map_or_else(String::new, |item| item.as_str().to_string());
        if !href.contains("download/file.php") {
            continue;
        }
        let url = absolute_with(&href, &base)?;
        let parts = url_split(&url)?;
        let query = parse_qs(&parts.query)?;
        let attachment_id = query
            .get("id")
            .and_then(|values| values.first())
            .cloned()
            .unwrap_or_default();
        if attachment_id.is_empty() || seen.contains(&attachment_id) {
            continue;
        }
        seen.insert(attachment_id.clone());
        let label = text_of_html(body.as_str())?;
        let name = if label.is_empty() {
            format!("attachment-{attachment_id}")
        } else {
            label
        };
        let start = caps.get(0).map_or(0, |item| item.start());
        let post_id = post_at(&html, start)?;
        out.push(object_value(
            "Download",
            json!({
                "url": url,
                "name": name,
                "attachment_id": attachment_id,
                "post_id": post_id,
            }),
        ));
    }
    Ok(out)
}

/// Port of `links_of` (`csrin.py:364`).
pub fn links_of(html: String, page_url: Option<String>) -> Result<Vec<serde_json::Value>, String> {
    let base = page_base(page_url);
    let own = lower(&url_split(&base)?.netloc);
    let anchor_re = compile(r"(?is)<a\b([^>]*)>(.*?)</a>")?;
    let href_re = compile(r#"(?i)href\s*=\s*"([^"]*)""#)?;
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for caps in anchor_re.captures_iter(&html) {
        let (Some(attrs), Some(body)) = (caps.get(1), caps.get(2)) else {
            continue;
        };
        let Some(href_match) = href_re.captures(attrs.as_str()) else {
            continue;
        };
        let href = py_strip(href_match.get(1).map_or("", |item| item.as_str())).to_string();
        let lowered_href = lower(&href);
        if !(lowered_href.starts_with("http://") || lowered_href.starts_with("https://")) {
            continue;
        }
        let url = absolute_with(&href, &base)?;
        let parts = url_split(&url)?;
        let host = lower(&parts.netloc);
        if host.is_empty() || host == own || host.ends_with(".rin.ru") {
            continue;
        }
        if IGNORED_PATHS.contains(&lower(&parts.path).as_str()) || seen.contains(&url) {
            continue;
        }
        seen.insert(url.clone());
        let label_text = text_of_html(body.as_str())?;
        let label = if label_text.is_empty() {
            host.clone()
        } else {
            label_text
        };
        let start = caps.get(0).map_or(0, |item| item.start());
        let post_id = post_at(&html, start)?;
        out.push(object_value(
            "Link",
            json!({
                "url": url,
                "label": label,
                "host": host,
                "post_id": post_id,
            }),
        ));
    }
    Ok(out)
}

/// Port of `page_count` (`csrin.py:396`).
pub fn page_count(html: String) -> Result<i64, String> {
    let mut best = 1_i64;
    for (href, _label, _klass) in anchors_inner(&html)? {
        if !href.contains("viewtopic.php") {
            continue;
        }
        let base = default_base();
        let url = absolute_with(&href, &base)?;
        let parts = url_split(&url)?;
        let query = parse_qs(&parts.query)?;
        if let Some(values) = query.get("start") {
            for value in values {
                if is_digit(value) {
                    let number = parse_int(value)?;
                    let candidate = number / 25 + 1;
                    if candidate > best {
                        best = candidate;
                    }
                }
            }
        }
    }
    Ok(best)
}

/// Port of `is_login_wall` (`csrin.py:410`).
pub fn is_login_wall(html: String, status: i64) -> Result<bool, String> {
    if status == 401 || status == 403 {
        return Ok(true);
    }
    let lowered = lower(&html);
    Ok(LOGIN_PHRASES.iter().any(|phrase| lowered.contains(phrase)))
}

fn safe_component_char(ch: char) -> bool {
    matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        || ('\u{0}'..='\u{1f}').contains(&ch)
}

/// Port of `safe_name` (`csrin.py:424`).
pub fn safe_name(name: String, fallback: String) -> Result<String, String> {
    let replaced = name.replace('\\', "/");
    let component = replaced
        .rsplit_once('/')
        .map_or(replaced.as_str(), |(_, tail)| tail);
    let cleaned: String = component
        .chars()
        .map(|ch| if safe_component_char(ch) { '_' } else { ch })
        .collect();
    let trimmed = cleaned.trim_matches(|ch| ch == ' ' || ch == '.');
    if trimmed.is_empty() {
        Ok(fallback)
    } else {
        Ok(trimmed.to_string())
    }
}

/// Port of `decode` (`csrin.py:472`).
pub fn decode(raw: Vec<u8>, charset: String) -> Result<String, String> {
    for encoding in [charset.as_str(), "utf-8", "cp1251"] {
        if encoding.is_empty() {
            continue;
        }
        match decode_once(&raw, encoding, false)? {
            Some(text) => return Ok(text),
            None => continue,
        }
    }
    match decode_once(&raw, "utf-8", true)? {
        Some(text) => Ok(text),
        None => Ok(String::new()),
    }
}

// ------------------------------------------------------------------ the wire

pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36";
pub const TIMEOUT: f64 = 30.0;
pub const ATTEMPTS: usize = 3;
pub const AUTH_HINT: &str = "cs.rin.ru needs a session for this page. Log in there once, then run `zaku auth csrin --cookie` with the forum's own Cookie header (F12 -> Network -> any viewtopic request -> Request Headers -> Cookie).";

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub data: Option<Vec<u8>>,
    pub timeout: f64,
}

#[derive(Debug, Clone, Default)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub final_url: String,
    pub content_type: String,
    pub set_cookies: Vec<String>,
}

pub trait Transport {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, String>;
}

fn url_host(url: &str) -> String {
    let after = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = after
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_string();
    lower(&host)
}

fn parse_charset(content_type: &str) -> String {
    let lowered = lower(content_type);
    if let Some((_, rest)) = lowered.split_once("charset=") {
        let value = rest
            .split([';', ' ', '\t', '\r', '\n'])
            .next()
            .unwrap_or("")
            .trim_matches('"')
            .to_string();
        return value;
    }
    String::new()
}

type Jar = Mutex<Vec<(String, Vec<(String, String)>)>>;

pub struct UreqTransport {
    jar: Jar,
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqTransport {
    pub fn new() -> Self {
        Self {
            jar: Mutex::new(Vec::new()),
        }
    }

    fn cookie_header(&self, host: &str) -> Option<String> {
        let jar = self.jar.lock().ok()?;
        let (_, cookies) = jar.iter().find(|(key, _)| key == host)?;
        if cookies.is_empty() {
            return None;
        }
        Some(
            cookies
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }

    fn store_cookies(&self, host: &str, values: &[String]) {
        let Ok(mut jar) = self.jar.lock() else {
            return;
        };
        let entry = match jar.iter().position(|(key, _)| key == host) {
            Some(index) => &mut jar[index].1,
            None => {
                jar.push((host.to_string(), Vec::new()));
                &mut jar.last_mut().expect("just pushed").1
            }
        };
        for raw in values {
            let first = raw.split(';').next().unwrap_or("").trim();
            let Some((name, value)) = first.split_once('=') else {
                continue;
            };
            let name = name.trim().to_string();
            let value = value.trim().to_string();
            if let Some(existing) = entry.iter_mut().find(|(key, _)| *key == name) {
                existing.1 = value;
            } else {
                entry.push((name, value));
            }
        }
    }
}

impl Transport for UreqTransport {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        let mut url = request.url.clone();
        let mut method = request.method.clone();
        let mut data = request.data.clone();
        let mut redirects = 0usize;
        loop {
            let host = url_host(&url);
            let mut headers = request.headers.clone();
            let has_cookie = headers
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case("cookie"));
            if !has_cookie && let Some(cookie) = self.cookie_header(&host) {
                headers.push(("Cookie".to_string(), cookie));
            }
            let tls = ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build();
            let config = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs_f64(request.timeout.max(0.1))))
                .http_status_as_error(false)
                .max_redirects(0)
                .proxy(ureq::Proxy::try_from_env())
                .tls_config(tls)
                .build();
            let agent: ureq::Agent = config.into();
            let outcome = if method.eq_ignore_ascii_case("POST") {
                let mut builder = agent.post(&url);
                for (key, value) in &headers {
                    builder = builder.header(key.as_str(), value.as_str());
                }
                builder.send(data.clone().unwrap_or_default())
            } else {
                let mut builder = agent.get(&url);
                for (key, value) in &headers {
                    builder = builder.header(key.as_str(), value.as_str());
                }
                builder.call()
            };
            let mut response = match outcome {
                Ok(response) => response,
                Err(error) => return Err(format!("URLError: {error}")),
            };
            let status = response.status().as_u16();
            let content_type = response
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_string();
            let set_cookies: Vec<String> = response
                .headers()
                .get_all("set-cookie")
                .iter()
                .filter_map(|value| value.to_str().ok())
                .map(str::to_string)
                .collect();
            self.store_cookies(&host, &set_cookies);
            let location = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            if matches!(status, 301 | 302 | 303 | 307 | 308)
                && let Some(location) = location
                && redirects < 10
            {
                url = url_join(&url, &location);
                if matches!(status, 301..=303) && method.eq_ignore_ascii_case("POST") {
                    method = "GET".to_string();
                    data = None;
                }
                redirects += 1;
                continue;
            }
            let body = response
                .body_mut()
                .with_config()
                .limit(u64::MAX)
                .read_to_vec()
                .map_err(|error| format!("OSError: {error}"))?;
            return Ok(HttpResponse {
                status,
                body,
                final_url: url,
                content_type,
                set_cookies,
            });
        }
    }
}

/// Port of `opener` (`csrin.py:445`): one cookie-carrying transport per run.
pub fn opener() -> UreqTransport {
    UreqTransport::new()
}

/// Port of `request` (`csrin.py:461`).
pub fn request(url: &str, cookie: &str, referer: &str) -> HttpRequest {
    let mut headers: Vec<(String, String)> = vec![
        ("User-Agent".to_string(), UA.to_string()),
        ("Accept-Language".to_string(), "en;q=0.9".to_string()),
        (
            "Accept".to_string(),
            "text/html,application/xhtml+xml".to_string(),
        ),
    ];
    if !referer.is_empty() {
        headers.push(("Referer".to_string(), referer.to_string()));
    }
    if !cookie.is_empty() {
        headers.push(("Cookie".to_string(), cookie.to_string()));
    }
    HttpRequest {
        method: "GET".to_string(),
        url: url.to_string(),
        headers,
        data: None,
        timeout: TIMEOUT,
    }
}

fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        410 => "Gone",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

pub fn fetch_with_sleep(
    transport: &dyn Transport,
    url: &str,
    cookie: &str,
    referer: &str,
    timeout: f64,
    attempts: usize,
    sleep: &mut dyn FnMut(f64),
) -> Result<(String, String), String> {
    let mut last = String::new();
    for attempt in 0..attempts {
        let mut req = request(url, cookie, referer);
        req.timeout = timeout;
        match transport.send(&req) {
            Ok(response) => {
                if response.status == 401 || response.status == 403 {
                    return Err(AUTH_HINT.to_string());
                }
                if response.status >= 400 {
                    last = format!(
                        "HTTPError: HTTP Error {}: {}",
                        response.status,
                        status_reason(response.status)
                    );
                } else {
                    let charset = parse_charset(&response.content_type);
                    let text = decode(response.body, charset)?;
                    if is_login_wall(text.clone(), i64::from(response.status))? {
                        return Err(AUTH_HINT.to_string());
                    }
                    let final_url = if response.final_url.is_empty() {
                        url.to_string()
                    } else {
                        response.final_url
                    };
                    return Ok((text, final_url));
                }
            }
            Err(error) => last = error,
        }
        if attempt + 1 < attempts {
            sleep(1.5 * (attempt + 1) as f64);
        }
    }
    Err(format!("could not fetch {url} ({last})"))
}

/// Port of `fetch` (`csrin.py:489`).
pub fn fetch_with(
    transport: &dyn Transport,
    url: &str,
    cookie: &str,
    referer: &str,
    timeout: f64,
    attempts: usize,
) -> Result<(String, String), String> {
    let mut sleep = |seconds: f64| {
        if seconds > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(seconds));
        }
    };
    fetch_with_sleep(
        transport, url, cookie, referer, timeout, attempts, &mut sleep,
    )
}

/// Port of `fetch` (`csrin.py:489`) with the shared opener.
pub fn fetch(url: &str, cookie: &str, referer: &str) -> Result<(String, String), String> {
    let transport = opener();
    fetch_with(&transport, url, cookie, referer, TIMEOUT, ATTEMPTS)
}

/// Port of `cookie` (`csrin.py:525`): environment first, then the stored file.
pub fn cookie() -> String {
    let from_env = std::env::var("ZY_CSRIN_COOKIE").unwrap_or_default();
    let trimmed = from_env.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    fixauth_rs::port::load_csrin(serde_json::Value::String(String::new())).unwrap_or_default()
}

// --------------------------------------------------------------- typed views

#[derive(Debug, Clone, Default)]
pub struct Topic {
    pub topic_id: String,
    pub title: String,
    pub url: String,
    pub replies: i64,
    pub views: i64,
    pub forum_id: String,
}

impl Topic {
    pub fn to_dict(&self) -> Value {
        json!({
            "topic_id": self.topic_id,
            "title": self.title,
            "url": self.url,
            "replies": self.replies,
            "views": self.views,
            "forum_id": self.forum_id,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Download {
    pub url: String,
    pub name: String,
    pub attachment_id: String,
    pub post_id: String,
}

impl Download {
    pub fn to_dict(&self) -> Value {
        json!({
            "url": self.url,
            "name": self.name,
            "attachment_id": self.attachment_id,
            "post_id": self.post_id,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Link {
    pub url: String,
    pub label: String,
    pub host: String,
    pub post_id: String,
}

impl Link {
    pub fn to_dict(&self) -> Value {
        json!({
            "url": self.url,
            "label": self.label,
            "host": self.host,
            "post_id": self.post_id,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Thread {
    pub topic_id: String,
    pub title: String,
    pub url: String,
    pub downloads: Vec<Download>,
    pub links: Vec<Link>,
    pub pages: i64,
}

impl Thread {
    pub fn to_dict(&self) -> Value {
        json!({
            "topic_id": self.topic_id,
            "title": self.title,
            "url": self.url,
            "pages": self.pages,
            "downloads": self.downloads.iter().map(Download::to_dict).collect::<Vec<_>>(),
            "links": self.links.iter().map(Link::to_dict).collect::<Vec<_>>(),
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Search {
    pub term: String,
    pub url: String,
    pub topics: Vec<Topic>,
}

impl Search {
    pub fn to_dict(&self) -> Value {
        json!({
            "term": self.term,
            "url": self.url,
            "topics": self.topics.iter().map(Topic::to_dict).collect::<Vec<_>>(),
        })
    }
}

fn attrs_of<'a>(value: &'a Value, class: &str) -> Option<&'a serde_json::Map<String, Value>> {
    if value.get("$object").and_then(Value::as_str) != Some(class) {
        return None;
    }
    value.get("attrs")?.as_object()
}

fn text_attr(attrs: &serde_json::Map<String, Value>, key: &str) -> String {
    attrs
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn int_attr(attrs: &serde_json::Map<String, Value>, key: &str) -> i64 {
    attrs.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn topic_from_value(value: &Value) -> Option<Topic> {
    let attrs = attrs_of(value, "Topic")?;
    Some(Topic {
        topic_id: text_attr(attrs, "topic_id"),
        title: text_attr(attrs, "title"),
        url: text_attr(attrs, "url"),
        replies: int_attr(attrs, "replies"),
        views: int_attr(attrs, "views"),
        forum_id: text_attr(attrs, "forum_id"),
    })
}

fn download_from_value(value: &Value) -> Option<Download> {
    let attrs = attrs_of(value, "Download")?;
    Some(Download {
        url: text_attr(attrs, "url"),
        name: text_attr(attrs, "name"),
        attachment_id: text_attr(attrs, "attachment_id"),
        post_id: text_attr(attrs, "post_id"),
    })
}

fn link_from_value(value: &Value) -> Option<Link> {
    let attrs = attrs_of(value, "Link")?;
    Some(Link {
        url: text_attr(attrs, "url"),
        label: text_attr(attrs, "label"),
        host: text_attr(attrs, "host"),
        post_id: text_attr(attrs, "post_id"),
    })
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

// --------------------------------------------------------------- what commands do

/// Port of `search` (`csrin.py:532`) with an injected transport.
pub fn search_with(
    transport: &dyn Transport,
    term: &str,
    forum_id: &str,
    page: i64,
    cookie_text: &str,
) -> Result<Search, String> {
    let wanted = term.trim();
    if wanted.is_empty() {
        return Err("no search term given".to_string());
    }
    let url = search_url(wanted.to_string(), forum_id.to_string(), page)?;
    let active = if cookie_text.is_empty() {
        cookie()
    } else {
        cookie_text.to_string()
    };
    let referer = format!("{BASE}/");
    let (text, final_url) = fetch_with(transport, &url, &active, &referer, TIMEOUT, ATTEMPTS)?;
    let rows = topic_rows(text, Some(final_url.clone()))?;
    let topics = rows.iter().filter_map(topic_from_value).collect();
    Ok(Search {
        term: wanted.to_string(),
        url: final_url,
        topics,
    })
}

/// Port of `search` (`csrin.py:532`).
pub fn search(term: &str, forum_id: &str, page: i64, cookie_text: &str) -> Result<Search, String> {
    let transport = opener();
    search_with(&transport, term, forum_id, page, cookie_text)
}

/// Port of `forum` (`csrin.py:548`) with an injected transport.
pub fn forum_with(
    transport: &dyn Transport,
    forum_id: &str,
    page: i64,
    cookie_text: &str,
) -> Result<Vec<Topic>, String> {
    let url = forum_url(forum_id.to_string(), page)?;
    let active = if cookie_text.is_empty() {
        cookie()
    } else {
        cookie_text.to_string()
    };
    let referer = format!("{BASE}/");
    let (text, final_url) = fetch_with(transport, &url, &active, &referer, TIMEOUT, ATTEMPTS)?;
    let rows = topic_rows(text, Some(final_url))?;
    Ok(rows.iter().filter_map(topic_from_value).collect())
}

/// Port of `forum` (`csrin.py:548`).
pub fn forum(forum_id: &str, page: i64, cookie_text: &str) -> Result<Vec<Topic>, String> {
    let transport = opener();
    forum_with(&transport, forum_id, page, cookie_text)
}

/// Port of `thread` (`csrin.py:556`) with an injected transport.
pub fn thread_with(
    transport: &dyn Transport,
    topic: &str,
    start: i64,
    cookie_text: &str,
    with_links: bool,
) -> Result<Thread, String> {
    let topic_id = topic_id_of(topic.to_string())?;
    if topic_id.is_empty() {
        return Err(format!(
            "{} is not a topic id or a cs.rin.ru topic URL",
            py_repr(topic)
        ));
    }
    let url = topic_url(Value::String(topic_id.clone()), start)?;
    let active = if cookie_text.is_empty() {
        cookie()
    } else {
        cookie_text.to_string()
    };
    let referer = format!("{BASE}/");
    let (text, final_url) = fetch_with(transport, &url, &active, &referer, TIMEOUT, ATTEMPTS)?;
    let raw_title = thread_title(text.clone())?;
    let title = if raw_title.is_empty() {
        format!("t={topic_id}")
    } else {
        raw_title
    };
    let download_rows = downloads_of(text.clone(), Some(final_url.clone()))?;
    let downloads = download_rows
        .iter()
        .filter_map(download_from_value)
        .collect();
    let links = if with_links {
        let link_rows = links_of(text.clone(), Some(final_url.clone()))?;
        link_rows.iter().filter_map(link_from_value).collect()
    } else {
        Vec::new()
    };
    let pages = page_count(text)?;
    Ok(Thread {
        topic_id,
        title,
        url: final_url,
        downloads,
        links,
        pages,
    })
}

/// Port of `thread` (`csrin.py:556`).
pub fn thread(
    topic: &str,
    start: i64,
    cookie_text: &str,
    with_links: bool,
) -> Result<Thread, String> {
    let transport = opener();
    thread_with(&transport, topic, start, cookie_text, with_links)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        responses: RefCell<Vec<Result<HttpResponse, String>>>,
        requests: RefCell<Vec<HttpRequest>>,
    }

    impl Fake {
        fn new(responses: Vec<Result<HttpResponse, String>>) -> Self {
            Self {
                responses: RefCell::new(responses),
                requests: RefCell::new(Vec::new()),
            }
        }
    }

    impl Transport for Fake {
        fn send(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
            self.requests.borrow_mut().push(request.clone());
            let mut remaining = self.responses.borrow_mut();
            if remaining.is_empty() {
                Err("URLError: fake ran out of responses".to_string())
            } else {
                remaining.remove(0)
            }
        }
    }

    fn page(status: u16, body: &str) -> HttpResponse {
        HttpResponse {
            status,
            body: body.as_bytes().to_vec(),
            final_url: String::new(),
            content_type: "text/html; charset=utf-8".to_string(),
            set_cookies: Vec::new(),
        }
    }

    #[test]
    fn request_headers_match_the_original() {
        let req = request(
            "https://cs.rin.ru/forum/viewtopic.php?t=1",
            "sid=abc",
            "https://cs.rin.ru/forum/",
        );
        assert_eq!(req.method, "GET");
        assert_eq!(req.headers[0], ("User-Agent".to_string(), UA.to_string()));
        assert_eq!(
            req.headers[1],
            ("Accept-Language".to_string(), "en;q=0.9".to_string())
        );
        assert_eq!(
            req.headers[2],
            (
                "Accept".to_string(),
                "text/html,application/xhtml+xml".to_string()
            )
        );
        assert!(
            req.headers
                .contains(&("Referer".into(), "https://cs.rin.ru/forum/".into()))
        );
        assert!(req.headers.contains(&("Cookie".into(), "sid=abc".into())));
        let plain = request("https://cs.rin.ru/forum/", "", "");
        assert!(!plain.headers.iter().any(|(key, _)| key == "Referer"));
        assert!(!plain.headers.iter().any(|(key, _)| key == "Cookie"));
    }

    #[test]
    fn fetch_retries_dropped_connections_and_not_401() {
        let fake = Fake::new(vec![Err("URLError: dropped".into()), Ok(page(200, "ok"))]);
        let mut sleeps = Vec::new();
        {
            let mut sleep = |seconds: f64| sleeps.push(seconds);
            let (text, _) = fetch_with_sleep(
                &fake,
                "https://cs.rin.ru/forum/",
                "",
                "",
                TIMEOUT,
                ATTEMPTS,
                &mut sleep,
            )
            .unwrap();
            assert_eq!(text, "ok");
        }
        assert_eq!(sleeps, vec![1.5]);
        assert_eq!(fake.requests.borrow().len(), 2);

        let denied = Fake::new(vec![Ok(page(401, "")), Ok(page(200, "ok"))]);
        let mut sleeps = Vec::new();
        {
            let mut sleep = |seconds: f64| sleeps.push(seconds);
            let error = fetch_with_sleep(
                &denied,
                "https://cs.rin.ru/forum/",
                "",
                "",
                TIMEOUT,
                ATTEMPTS,
                &mut sleep,
            )
            .unwrap_err();
            assert_eq!(error, AUTH_HINT);
        }
        assert!(sleeps.is_empty());
        assert_eq!(denied.requests.borrow().len(), 1);

        let wall = Fake::new(vec![Ok(page(200, "You must be logged in"))]);
        let mut sleeps = Vec::new();
        {
            let mut sleep = |seconds: f64| sleeps.push(seconds);
            let error = fetch_with_sleep(
                &wall,
                "https://cs.rin.ru/forum/",
                "",
                "",
                TIMEOUT,
                ATTEMPTS,
                &mut sleep,
            )
            .unwrap_err();
            assert_eq!(error, AUTH_HINT);
        }
    }

    #[test]
    fn fetch_error_text_and_retry_schedule_match() {
        let fake = Fake::new(vec![
            Ok(page(404, "")),
            Ok(page(404, "")),
            Ok(page(404, "")),
        ]);
        let mut sleeps = Vec::new();
        {
            let mut sleep = |seconds: f64| sleeps.push(seconds);
            let error = fetch_with_sleep(
                &fake,
                "https://cs.rin.ru/x",
                "",
                "",
                TIMEOUT,
                ATTEMPTS,
                &mut sleep,
            )
            .unwrap_err();
            assert_eq!(
                error,
                "could not fetch https://cs.rin.ru/x (HTTPError: HTTP Error 404: Not Found)"
            );
        }
        assert_eq!(sleeps, vec![1.5, 3.0]);
    }

    #[test]
    fn search_parses_topic_rows_offline() {
        let html = r#"<dl class="row-item"><a class="topictitle" href="viewtopic.php?t=123&sid=abc">Hollow Knight</a><span class="posts">12</span><span class="views">340</span></dl>
<a class="topictitle" href="viewtopic.php?t=456">Second Thread</a>"#;
        let mut response = page(200, html);
        response.final_url =
            "https://cs.rin.ru/forum/search.php?keywords=hollow+knight".to_string();
        let fake = Fake::new(vec![Ok(response)]);
        let found = search_with(&fake, "hollow knight", "22", 0, "sid=abc").unwrap();
        assert_eq!(found.term, "hollow knight");
        assert_eq!(found.topics.len(), 2);
        assert_eq!(found.topics[0].topic_id, "123");
        assert_eq!(found.topics[0].title, "Hollow Knight");
        assert_eq!(found.topics[0].replies, 12);
        assert_eq!(found.topics[0].views, 340);
        assert_eq!(found.topics[0].forum_id, "");
        assert_eq!(found.topics[1].topic_id, "456");
        let requests = fake.requests.borrow();
        assert_eq!(requests.len(), 1);
        assert!(
            requests[0]
                .url
                .starts_with("https://cs.rin.ru/forum/search.php?keywords=hollow+knight&terms=all")
        );
        assert!(requests[0].url.contains("fid%5B%5D=22"));
        assert!(
            requests[0]
                .headers
                .contains(&("Cookie".into(), "sid=abc".into()))
        );
        assert!(
            requests[0]
                .headers
                .contains(&("Referer".into(), "https://cs.rin.ru/forum/".into()))
        );
        let empty = Fake::new(Vec::new());
        assert_eq!(
            search_with(&empty, "   ", "", 0, "").unwrap_err(),
            "no search term given"
        );
        assert!(empty.requests.borrow().is_empty());
    }

    #[test]
    fn thread_reads_title_downloads_links_and_pages_offline() {
        let html = r#"<html><h2>Game Thread</h2><div id="p99"></div>
<a href="download/file.php?id=7&sid=zz">Fix.zip</a>
<a href="https://mirror.example/fix.zip">Mirror</a>
<a href="viewtopic.php?t=321&start=50">3</a></html>"#;
        let mut response = page(200, html);
        response.final_url = "https://cs.rin.ru/forum/viewtopic.php?t=321".to_string();
        let fake = Fake::new(vec![Ok(response)]);
        let found = thread_with(&fake, "321", 0, "sid=zz", true).unwrap();
        assert_eq!(found.topic_id, "321");
        assert_eq!(found.title, "Game Thread");
        assert_eq!(found.pages, 3);
        assert_eq!(found.downloads.len(), 1);
        assert_eq!(found.downloads[0].attachment_id, "7");
        assert_eq!(found.downloads[0].name, "Fix.zip");
        assert_eq!(found.downloads[0].post_id, "99");
        assert_eq!(
            found.downloads[0].url,
            "https://cs.rin.ru/forum/download/file.php?id=7"
        );
        assert_eq!(found.links.len(), 1);
        assert_eq!(found.links[0].host, "mirror.example");
        assert_eq!(found.links[0].label, "Mirror");
        let requests = fake.requests.borrow();
        assert_eq!(
            requests[0].url,
            "https://cs.rin.ru/forum/viewtopic.php?t=321"
        );
        let no_links =
            thread_with(&Fake::new(vec![Ok(page(200, html))]), "321", 0, "", false).unwrap();
        assert!(no_links.links.is_empty());
        let bad = thread_with(&Fake::new(Vec::new()), "abc", 0, "", true).unwrap_err();
        assert_eq!(bad, "'abc' is not a topic id or a cs.rin.ru topic URL");
    }

    #[test]
    fn decode_falls_back_to_cp1251() {
        let cyrillic = "Привет";
        let raw: Vec<u8> = cyrillic
            .chars()
            .map(|ch| {
                let code = ch as u32;
                if (0x0410..=0x042F).contains(&code) {
                    (code - 0x0410 + 0xC0) as u8
                } else if (0x0430..=0x044F).contains(&code) {
                    (code - 0x0430 + 0xE0) as u8
                } else {
                    ch as u8
                }
            })
            .collect();
        assert_eq!(decode(raw, String::new()).unwrap(), "Привет");
    }
}
