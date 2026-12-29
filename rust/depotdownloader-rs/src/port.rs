//! The Rust port of the deterministic planning, parsing and probing helpers of
//! `depotdownloader.py`.

#![forbid(unsafe_code)]

use serde_json::{Value, json};

const LANGUAGE_WORDS: &[&str] = &[
    "language",
    "languages",
    "lang",
    "localization",
    "localisation",
    "english",
    "french",
    "german",
    "spanish",
    "italian",
    "portuguese",
    "russian",
    "polish",
    "japanese",
    "korean",
    "chinese",
    "dutch",
    "swedish",
    "norwegian",
    "danish",
    "finnish",
    "czech",
    "hungarian",
    "turkish",
    "arabic",
    "brazilian",
    "latam",
    "latino",
    "schinese",
    "tchinese",
];

const CANDIDATE_FLAGS: &[&str] = &[
    "-app",
    "-password",
    "-username",
    "-dir",
    "-os",
    "-osarch",
    "-all-platforms",
    "-language",
    "-all-languages",
    "-filelist",
    "-manifest",
    "-manifestfile",
    "-depotkeys",
    "-apptoken",
    "-branch",
    "-branchpassword",
    "-betapassword",
    "-cellid",
    "-validate",
    "-verify-all",
    "-manifest-only",
    "-use-lancache",
    "-max-downloads",
    "-maxthreads",
    "-username",
    "-steamguard",
    "-qr",
];

const KNOWN_FLAGS: &[&str] = &[
    "-app",
    "-depot",
    "-manifest",
    "-manifestfile",
    "-dir",
    "-depotkeys",
    "-apptoken",
    "-packagetoken",
    "-max-downloads",
    "-filelist",
    "-validate",
    "-verify-all",
    "-branch",
    "-branchpassword",
    "-beta",
    "-betapassword",
    "-language",
    "-all-languages",
    "-all-platforms",
    "-all-archs",
    "-os",
    "-osarch",
    "-manifest-only",
    "-cellid",
    "-use-lancache",
    "-username",
    "-password",
    "-user",
    "-pass",
    "-loginid",
    "-qr",
    "-remember-password",
    "-pubfile",
    "-ugc",
    "-lowviolence",
    "-no-mobile",
    "-debug",
    "--version",
    "--help",
];

fn py_ws(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch as u32, 0x1C..=0x1F)
}

fn trim_py(s: &str) -> &str {
    s.trim_matches(py_ws)
}

fn skip_ws(chars: &[char], mut i: usize) -> (usize, bool) {
    let start = i;
    while i < chars.len() && py_ws(chars[i]) {
        i += 1;
    }
    (i, i > start)
}

fn chars_eq_ignore_case(chars: &[char], at: usize, word: &str) -> bool {
    for (offset, expected) in word.chars().enumerate() {
        let index = at + offset;
        if index >= chars.len() {
            return false;
        }
        if !chars[index].eq_ignore_ascii_case(&expected) {
            return false;
        }
    }
    true
}

fn normalize_digits(digits: &str) -> String {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

fn number_key(digits: &str) -> Value {
    let normalized = normalize_digits(digits);
    match normalized.parse::<i64>() {
        Ok(n) => json!(n),
        Err(_) => json!({"$int": normalized}),
    }
}

/// Port of `manifest_dates` (`depotdownloader.py:201`).
pub fn manifest_dates(lines: Vec<String>) -> Result<Value, String> {
    let mut pairs: Vec<(Value, Value)> = Vec::new();
    for line in lines {
        let chars: Vec<char> = line.chars().collect();
        let (mut i, _) = skip_ws(&chars, 0);
        if !chars_eq_ignore_case(&chars, i, "manifest") {
            continue;
        }
        i += "manifest".len();
        let (next, had_ws) = skip_ws(&chars, i);
        if !had_ws {
            continue;
        }
        i = next;
        let digit_start = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if i == digit_start {
            continue;
        }
        let gid: String = chars[digit_start..i].iter().collect();
        let (next, _) = skip_ws(&chars, i);
        i = next;
        if i >= chars.len() || chars[i] != '(' {
            continue;
        }
        i += 1;
        let content_start = i;
        while i < chars.len() && chars[i] != ')' {
            i += 1;
        }
        if i >= chars.len() || i == content_start {
            continue;
        }
        let when_raw: String = chars[content_start..i].iter().collect();
        i += 1;
        let (next, _) = skip_ws(&chars, i);
        if next != chars.len() {
            continue;
        }
        let when = trim_py(&when_raw).to_string();
        if when.is_empty() {
            continue;
        }
        let key = number_key(&gid);
        if let Some((_, value)) = pairs.iter_mut().find(|(k, _)| *k == key) {
            *value = Value::String(when);
        } else {
            pairs.push((key, Value::String(when)));
        }
    }
    let items: Vec<Value> = pairs
        .into_iter()
        .map(|(k, v)| Value::Array(vec![k, v]))
        .collect();
    Ok(json!({"$dict": items}))
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Port of `transferred_bytes` (`depotdownloader.py:249`).
pub fn transferred_bytes(lines: Vec<String>) -> Result<i64, String> {
    let mut best: i64 = 0;
    let mut lines = lines;
    for line in &mut lines {
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0usize;
        while i < chars.len() {
            if !chars_eq_ignore_case(&chars, i, "downloaded") {
                i += 1;
                continue;
            }
            if i > 0 && is_word(chars[i - 1]) {
                i += 1;
                continue;
            }
            let after_word = i + "downloaded".len();
            if after_word < chars.len() && is_word(chars[after_word]) {
                i += 1;
                continue;
            }
            let (mut j, had_ws) = skip_ws(&chars, after_word);
            if !had_ws {
                i += 1;
                continue;
            }
            let digit_start = j;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j == digit_start {
                i += 1;
                continue;
            }
            let digits: String = chars[digit_start..j].iter().collect();
            let (next, had_ws) = skip_ws(&chars, j);
            if !had_ws {
                i += 1;
                continue;
            }
            j = next;
            if !chars_eq_ignore_case(&chars, j, "bytes") {
                i += 1;
                continue;
            }
            let after_bytes = j + "bytes".len();
            if after_bytes < chars.len() && is_word(chars[after_bytes]) {
                i += 1;
                continue;
            }
            let value = digits.parse::<i64>().unwrap_or(i64::MAX);
            if value > best {
                best = value;
            }
            break;
        }
    }
    Ok(best)
}

/// Port of `redact` (`depotdownloader.py:359`).
pub fn redact(argv: Vec<String>) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::with_capacity(argv.len());
    let mut hide_next = false;
    for token in argv {
        let low = token.to_lowercase();
        if hide_next {
            out.push("***".to_string());
            hide_next = false;
            continue;
        }
        out.push(token.clone());
        if low == "--password" || low == "-password" || low == "-pw" {
            hide_next = true;
        } else if (low.starts_with("--password=") || low.starts_with("-password="))
            && let Some(last) = out.last_mut()
        {
            let prefix = token.split_once('=').map_or("", |(p, _)| p);
            *last = format!("{prefix}=***");
        }
    }
    Ok(out)
}

/// Port of `flags_in_binary` (`depotdownloader.py:478`).
pub fn flags_in_binary(path: std::path::PathBuf) -> Result<Value, String> {
    let empty = json!({"$set": []});
    let mut file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(_) => return Ok(empty),
    };
    let mut head = Vec::new();
    let limit = 1usize << 20;
    let mut buf = [0u8; 8192];
    while head.len() < limit {
        use std::io::Read;
        let want = (limit - head.len()).min(buf.len());
        match file.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => head.extend_from_slice(&buf[..n]),
            Err(_) => return Ok(empty),
        }
    }
    if !head.windows(4).any(|w| w == b"BSJB") {
        return Ok(empty);
    }
    let blob = match std::fs::read(&path) {
        Ok(blob) => blob,
        Err(_) => return Ok(empty),
    };
    let mut units: Vec<u16> = Vec::with_capacity(blob.len() / 2);
    let (pairs, _) = blob.as_chunks::<2>();
    for pair in pairs {
        units.push(u16::from_le_bytes(*pair));
    }
    let decoded: String = char::decode_utf16(units).filter_map(Result::ok).collect();
    let wide = decoded.to_lowercase();
    let mut seen: Vec<&str> = Vec::new();
    for flag in CANDIDATE_FLAGS {
        if !seen.contains(flag) && wide.contains(flag) {
            seen.push(flag);
        }
    }
    Ok(json!({"$set": seen}))
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Object(o) => {
            if let Some(Value::String(s)) = o.get("$path") {
                return s.clone();
            }
            if let Some(Value::Array(items)) = o.get("$utf16") {
                let units: Vec<u16> = items
                    .iter()
                    .filter_map(|x| x.as_u64())
                    .map(|x| x as u16)
                    .collect();
                return String::from_utf16_lossy(&units);
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn int_of(value: &Value) -> i64 {
    match value {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Value::Object(o) => {
            if let Some(Value::String(s)) = o.get("$int") {
                s.parse::<i64>().unwrap_or(i64::MAX)
            } else if let Some(Value::String(s)) = o.get("$float") {
                s.parse::<f64>().unwrap_or(0.0) as i64
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn bool_of(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        _ => false,
    }
}

fn value_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn class_attrs<'a>(value: &'a Value, name: &str) -> Option<&'a serde_json::Map<String, Value>> {
    let o = value.as_object()?;
    if let (Some(Value::String(tag)), Some(Value::Object(attrs))) =
        (o.get("$object"), o.get("attrs"))
        && tag == name
    {
        return Some(attrs);
    }
    if o.len() == 1
        && let Some(Value::Object(inner)) = o.get("$object")
        && let (Some(Value::String(tag)), Some(Value::Object(attrs))) =
            (inner.get("$object"), inner.get("attrs"))
        && tag == name
    {
        return Some(attrs);
    }
    None
}

fn attrs_or_self<'a>(value: &'a Value, name: &str) -> Option<&'a serde_json::Map<String, Value>> {
    if let Some(attrs) = class_attrs(value, name) {
        return Some(attrs);
    }
    let o = value.as_object()?;
    if o.contains_key("$object") && o.contains_key("attrs") {
        return None;
    }
    Some(o)
}

fn home_dir() -> Option<String> {
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.is_empty()
    {
        return Some(profile);
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return Some(home);
    }
    let drive = std::env::var("HOMEDRIVE").ok()?;
    let path = std::env::var("HOMEPATH").ok()?;
    if drive.is_empty() && path.is_empty() {
        None
    } else {
        Some(format!("{drive}{path}"))
    }
}

fn expand_user(path: &str) -> String {
    if path == "~" {
        return home_dir().unwrap_or_else(|| path.to_string());
    }
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"))
        && let Some(home) = home_dir()
    {
        let sep = if path.as_bytes().get(1) == Some(&b'\\') {
            "\\"
        } else {
            "/"
        };
        let home = home.trim_end_matches(['/', '\\']);
        return format!("{home}{sep}{rest}");
    }
    path.to_string()
}

/// Windows `pathlib.Path(...)` string form: forward slashes become backslashes,
/// repeated separators and `.` parts are dropped, and an empty path is `.`.
fn py_path_string(raw: &str) -> String {
    if raw.is_empty() {
        return ".".to_string();
    }
    let expanded = expand_user(raw);
    let replaced = expanded.replace('/', "\\");
    let prefix = if replaced.starts_with("\\\\") {
        "\\\\"
    } else if replaced.starts_with('\\') {
        "\\"
    } else {
        ""
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in replaced.split('\\') {
        if part.is_empty() || part == "." {
            continue;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return if prefix.is_empty() {
            ".".to_string()
        } else {
            prefix.to_string()
        };
    }
    format!("{prefix}{}", parts.join("\\"))
}

fn canonical_depot(value: &Value) -> Value {
    if let Some(o) = value.as_object() {
        if o.len() == 2
            && o.get("$object").and_then(|v| v.as_str()) == Some("Depot")
            && o.get("attrs").is_some_and(|v| v.is_object())
        {
            return value.clone();
        }
        if o.len() == 1
            && let Some(Value::Object(inner)) = o.get("$object")
            && inner.get("$object").and_then(|v| v.as_str()) == Some("Depot")
            && inner.get("attrs").is_some_and(|v| v.is_object())
        {
            return Value::Object(inner.clone());
        }
    }
    value.clone()
}

fn warn_py(message: &str) {
    use std::io::Write;
    let mut stderr = std::io::stderr().lock();
    let _ = writeln!(stderr, "  !! {message}");
    let _ = stderr.flush();
}

fn read_credentials() -> (String, String) {
    if let Ok(user) = std::env::var("ZC_STEAM_USER") {
        let user = trim_py(&user).to_string();
        if !user.is_empty() {
            let password = std::env::var("ZC_STEAM_PASS").unwrap_or_default();
            return (user, password);
        }
    }
    let Some(home) = home_dir() else {
        return (String::new(), String::new());
    };
    let path = std::path::Path::new(&home)
        .join(".steam")
        .join("credentials");
    let Ok(bytes) = std::fs::read(&path) else {
        return (String::new(), String::new());
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut user = String::new();
    let mut password = String::new();
    for line in text.lines() {
        let line = trim_py(line);
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        let key = trim_py(key).to_lowercase();
        let value = trim_py(value).to_string();
        if key == "username" {
            user = value;
        } else if key == "password" {
            password = value;
        }
    }
    if user.is_empty() {
        (String::new(), String::new())
    } else {
        (user, password)
    }
}

pub struct VersionInfo {
    raw: String,
    fork: bool,
    known: bool,
    flags: Vec<String>,
    flags_text: Option<String>,
    flags_bad: Option<&'static str>,
    non_iterable_flags: Option<&'static str>,
    construction_error: Option<String>,
    thread_flag: String,
    invalid_type: Option<&'static str>,
}

/// The error constructing `version` raises, before `build_argv` body runs in the original.
pub fn validate_version(version: Option<&Value>) -> Result<(), String> {
    match parse_version(version).construction_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn parse_version(value: Option<&Value>) -> VersionInfo {
    let mut info = VersionInfo {
        raw: String::new(),
        fork: false,
        known: false,
        flags: Vec::new(),
        flags_text: None,
        flags_bad: None,
        non_iterable_flags: None,
        construction_error: None,
        thread_flag: String::new(),
        invalid_type: None,
    };
    let Some(value) = value else {
        return info;
    };
    let Some(attrs) = class_attrs(value, "Version") else {
        if value_truthy(value) {
            info.invalid_type = Some(py_type_name(value));
        }
        return info;
    };
    if let Some(v) = attrs.get("raw") {
        info.raw = text_of(v);
    }
    if let Some(v) = attrs.get("fork") {
        info.fork = bool_of(v);
    }
    if let Some(v) = attrs.get("known") {
        info.known = bool_of(v);
    }
    if let Some(flags) = attrs.get("flags") {
        match flags {
            Value::Array(items) => {
                for item in items {
                    info.flags.push(text_of(item));
                }
            }
            Value::Object(o) => match o.get("$set").or_else(|| o.get("$tuple")) {
                Some(Value::Array(items)) => {
                    for item in items {
                        info.flags.push(text_of(item));
                    }
                }
                Some(_) => {}
                None => {
                    for key in o.keys() {
                        info.flags.push(key.clone());
                    }
                }
            },
            Value::String(text) => {
                info.flags_text = Some(text.clone());
            }
            other => {
                if value_truthy(other) {
                    info.flags_bad = Some(py_type_name(other));
                }
                if matches!(other, Value::Null | Value::Bool(_) | Value::Number(_)) {
                    info.non_iterable_flags = Some(py_type_name(other));
                }
            }
        }
    }
    if let Some(v) = attrs.get("thread_flag") {
        info.thread_flag = text_of(v);
    }
    if info.thread_flag.is_empty()
        && let Some(bad) = info.non_iterable_flags
    {
        info.construction_error = Some(format!(
            "TypeError: argument of type '{bad}' is not a container or iterable"
        ));
        return info;
    }
    if info.thread_flag.is_empty() {
        if info.flags.iter().any(|f| f == "-max-downloads") {
            info.thread_flag = "-max-downloads".to_string();
        } else if info.flags.iter().any(|f| f == "-maxthreads") {
            info.thread_flag = "-maxthreads".to_string();
        }
    }
    info
}

fn version_supports(version: &VersionInfo, flag: &str) -> Result<bool, String> {
    if let Some(bad) = version.flags_bad {
        return Err(format!(
            "TypeError: argument of type '{bad}' is not a container or iterable"
        ));
    }
    if let Some(text) = &version.flags_text
        && !text.is_empty()
    {
        return Ok(text.contains(flag));
    }
    if !version.flags.is_empty() {
        return Ok(version.flags.iter().any(|f| f == flag));
    }
    Ok(version.known && version.fork)
}

fn looks_like_language(name: &str) -> bool {
    let low = name.to_lowercase();
    LANGUAGE_WORDS.iter().any(|word| low.contains(word))
}

fn py_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_i64() || n.is_u64() => "int",
        Value::Number(_) => "float",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

struct DepotInfo {
    raw: Value,
    depot_id: i64,
    manifest_id: i64,
    branch: String,
    index: i64,
    name: String,
    oslist: String,
    language: String,
    content_below_threshold: bool,
}

fn parse_depot(value: &Value, missing_attr: &str) -> Result<DepotInfo, String> {
    let attrs = class_attrs(value, "Depot").ok_or_else(|| {
        format!(
            "AttributeError: '{}' object has no attribute '{}'",
            py_type_name(value),
            missing_attr
        )
    })?;
    let get = |key: &str| attrs.get(key);
    Ok(DepotInfo {
        raw: canonical_depot(value),
        depot_id: get("depot_id").map(int_of).unwrap_or(0),
        manifest_id: get("manifest_id").map(int_of).unwrap_or(0),
        branch: get("branch")
            .map(text_of)
            .unwrap_or_else(|| "public".to_string()),
        index: get("index").map(int_of).unwrap_or(0),
        name: get("name").map(text_of).unwrap_or_default(),
        oslist: get("oslist").map(text_of).unwrap_or_default(),
        language: get("language").map(text_of).unwrap_or_default(),
        content_below_threshold: get("content_below_threshold").is_some_and(bool_of),
    })
}

impl DepotInfo {
    fn role(&self) -> &'static str {
        if (1..=6).contains(&self.depot_id) {
            return "runtime";
        }
        if !self.language.is_empty() || looks_like_language(&self.name) {
            return "language";
        }
        if self.depot_id < 1000 {
            return if self.content_below_threshold {
                "content"
            } else {
                "config"
            };
        }
        if !self.oslist.is_empty() || !self.name.is_empty() {
            "content"
        } else {
            "unknown"
        }
    }

    fn known(&self) -> bool {
        self.manifest_id > 0
    }

    fn is_language(&self) -> bool {
        self.role() == "language"
    }
}

fn py_repr_str(s: &str) -> String {
    let has_single = s.contains('\'');
    let has_double = s.contains('"');
    let quote = if has_single && !has_double { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7F => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn manifest_sidecar(value: &Value) -> Option<String> {
    Some(text_of(value))
}

fn parse_manifest_files(value: Option<&Value>) -> Result<Vec<(i64, String)>, &'static str> {
    let mut out = Vec::new();
    let Some(value) = value else {
        return Ok(out);
    };
    if !value_truthy(value) {
        return Ok(out);
    }
    match value {
        Value::Object(o) => {
            if let Some(Value::Array(pairs)) = o.get("$dict") {
                for pair in pairs {
                    let Some([key, val]) = pair.as_array().map(Vec::as_slice) else {
                        continue;
                    };
                    if let Some(sidecar) = manifest_sidecar(val) {
                        out.push((int_of(key), sidecar));
                    }
                }
            } else {
                // A plain `{depot: path}` object, as `download_depot` and
                // `download` build it.
                for (key, val) in o {
                    if let Ok(id) = key.trim().parse::<i64>()
                        && let Some(sidecar) = manifest_sidecar(val)
                    {
                        out.push((id, sidecar));
                    }
                }
            }
            Ok(out)
        }
        other => Err(py_type_name(other)),
    }
}

/// Port of `build_argv` (`depotdownloader.py:811`).
#[allow(clippy::too_many_arguments)]
pub fn build_argv(
    exe: Vec<String>,
    appid: i64,
    depots: Vec<Value>,
    dest: std::path::PathBuf,
    creds: Option<Value>,
    branch: String,
    language: String,
    max_threads: i64,
    validate: bool,
    filelist: String,
    manifest_files: Option<Value>,
    keys_file: Option<std::path::PathBuf>,
    app_token: String,
    extra: Option<Vec<String>>,
    version: Option<Value>,
) -> Result<Vec<String>, String> {
    let version = parse_version(version.as_ref());
    if let Some(error) = &version.construction_error {
        return Err(error.clone());
    }
    let (user, password) = match creds.as_ref() {
        None => read_credentials(),
        Some(value) if !value_truthy(value) => read_credentials(),
        Some(value) => {
            if let Some(attrs) = class_attrs(value, "Credentials") {
                let user = attrs.get("user").map(text_of).unwrap_or_default();
                let password = attrs.get("password").map(text_of).unwrap_or_default();
                (user, password)
            } else {
                return Err(format!(
                    "AttributeError: '{}' object has no attribute 'anonymous'",
                    py_type_name(value)
                ));
            }
        }
    };
    let mut argv = exe;
    if !user.is_empty() {
        argv.push("-username".to_string());
        argv.push(user);
        argv.push("-password".to_string());
        argv.push(password);
    }
    argv.push("-app".to_string());
    argv.push(appid.to_string());
    let mut depots: Vec<DepotInfo> = depots
        .iter()
        .map(|depot| parse_depot(depot, "depot_id"))
        .collect::<Result<_, _>>()?;
    depots.sort_by_key(|d| d.depot_id);
    let manifest_files = parse_manifest_files(manifest_files.as_ref());
    let manifest_files_bad = manifest_files.as_ref().err().copied();
    let manifest_files = manifest_files.unwrap_or_default();
    for depot in depots {
        if !depot.known() {
            continue;
        }
        argv.push("-depot".to_string());
        argv.push(depot.depot_id.to_string());
        if let Some(bad_type) = manifest_files_bad {
            return Err(format!(
                "AttributeError: '{bad_type}' object has no attribute 'get'"
            ));
        }
        if let Some((_, sidecar)) = manifest_files.iter().find(|(id, _)| *id == depot.depot_id) {
            argv.push("-manifestfile".to_string());
            argv.push(sidecar.clone());
        }
        argv.push("-manifest".to_string());
        argv.push(depot.manifest_id.to_string());
    }
    argv.push("-dir".to_string());
    argv.push(py_path_string(&dest.to_string_lossy()));
    if let Some(keys_file) = keys_file {
        argv.push("-depotkeys".to_string());
        argv.push(keys_file.to_string_lossy().to_string());
    }
    if !app_token.is_empty() {
        argv.push("-apptoken".to_string());
        argv.push(app_token);
    }
    if max_threads > 0 {
        if let Some(bad_type) = version.invalid_type {
            return Err(format!(
                "AttributeError: '{bad_type}' object has no attribute 'thread_flag'"
            ));
        }
        if KNOWN_FLAGS.iter().any(|flag| *flag == version.thread_flag) {
            argv.push(version.thread_flag.clone());
            argv.push(max_threads.to_string());
        }
    }
    if !filelist.is_empty() {
        argv.push("-filelist".to_string());
        argv.push(filelist);
    }
    if !branch.is_empty() {
        if let Some(bad_type) = version.invalid_type {
            return Err(format!(
                "AttributeError: '{bad_type}' object has no attribute 'supports_branch'"
            ));
        }
        if version_supports(&version, "-branch")? {
            argv.push("-branch".to_string());
            argv.push(branch);
        }
    }
    if !language.is_empty() {
        if let Some(bad_type) = version.invalid_type {
            return Err(format!(
                "AttributeError: '{bad_type}' object has no attribute 'supports_branch'"
            ));
        }
        if version_supports(&version, "-branch")? {
            argv.push("-language".to_string());
            argv.push(language);
        }
    }
    if validate {
        if let Some(bad_type) = version.invalid_type {
            return Err(format!(
                "AttributeError: '{bad_type}' object has no attribute 'supports_validate'"
            ));
        }
        if version_supports(&version, "-validate")? {
            argv.push("-validate".to_string());
        } else {
            warn_py(
                "this build of DepotDownloader has no -validate; the manifest list will not be re-checked",
            );
        }
    }
    argv.extend(filtered_flags(extra.unwrap_or_default())?);
    Ok(argv)
}

/// Port of `build_plan` (`depotdownloader.py:920`).
#[allow(clippy::too_many_arguments)]
pub fn build_plan(
    _appid: i64,
    depots: Vec<Value>,
    _dest: std::path::PathBuf,
    branch: Option<String>,
    include_shared: bool,
    include_language: bool,
    only: Option<Vec<i64>>,
    exclude: Option<Vec<i64>>,
) -> Result<Value, String> {
    let branch_filter: Option<String> = branch.as_ref().filter(|value| !value.is_empty()).cloned();
    let only_set: Option<Vec<i64>> = only.filter(|v| !v.is_empty());
    let exclude_set: Vec<i64> = exclude.unwrap_or_default();
    let missing_attr = if branch_filter.is_some() {
        "branch"
    } else {
        "depot_id"
    };
    let parsed: Vec<DepotInfo> = depots
        .iter()
        .map(|depot| parse_depot(depot, missing_attr))
        .collect::<Result<_, _>>()?;
    let mut best: Vec<DepotInfo> = Vec::new();
    for depot in parsed {
        if let Some(filter) = &branch_filter
            && depot.branch != *filter
        {
            continue;
        }
        if let Some(current) = best.iter_mut().find(|d| d.depot_id == depot.depot_id) {
            if depot.index > current.index {
                *current = depot;
            }
        } else {
            best.push(depot);
        }
    }
    best.sort_by_key(|d| d.depot_id);

    let mut chosen: Vec<DepotInfo> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for depot in best {
        let role = depot.role();
        if exclude_set.contains(&depot.depot_id) {
            skipped.push(format!("depot {} was excluded by name", depot.depot_id));
            continue;
        }
        if let Some(set) = &only_set
            && !set.contains(&depot.depot_id)
        {
            skipped.push(format!(
                "depot {} ({role}) is not in the list {}",
                depot.depot_id, "you named"
            ));
            continue;
        }
        if (role == "config" || role == "runtime") && !include_shared {
            skipped.push(format!(
                "depot {} is {role}(pass --include-shared to fetch it)",
                depot.depot_id
            ));
            continue;
        }
        if role == "language" && !include_language {
            skipped.push(format!(
                "depot {} is a language pack {}",
                depot.depot_id, "(pass --include-language to fetch it)"
            ));
            continue;
        }
        if role == "unknown" && !include_shared {
            skipped.push(format!(
                "depot {} says nothing about what it {}",
                depot.depot_id, "is; fetching it anyway, review with `zaku info`"
            ));
        }
        if !depot.known() {
            let branch_repr = match &branch {
                Some(value) => py_repr_str(value),
                None => "None".to_string(),
            };
            skipped.push(format!(
                "depot {} has no manifest on {}",
                depot.depot_id, branch_repr
            ));
            continue;
        }
        chosen.push(depot);
    }
    let languages: Vec<String> = chosen
        .iter()
        .filter(|d| d.is_language())
        .map(|d| d.depot_id.to_string())
        .collect();
    let contents: Vec<String> = chosen
        .iter()
        .filter(|d| d.role() == "content")
        .map(|d| d.depot_id.to_string())
        .collect();
    if !languages.is_empty() && !contents.is_empty() {
        skipped.push(
            [
                "note: depots ",
                &languages.join(", "),
                " are language ",
                "packs and are going into the same directory as content depots ",
                &contents.join(", "),
                "; DepotDownloaderMod warns ",
                "against mixing them under one -dir",
            ]
            .concat(),
        );
    }
    let chosen_values: Vec<Value> = chosen.into_iter().map(|d| d.raw).collect();
    let skipped_values: Vec<Value> = skipped.into_iter().map(Value::String).collect();
    Ok(json!({
        "$tuple": [Value::Array(chosen_values), Value::Array(skipped_values)]
    }))
}

fn line_is_informational(low: &str) -> bool {
    [
        "using anonymous account",
        "no username given",
        "using cached credentials",
        "not using provided login information",
        "using steam3 authentication",
    ]
    .iter()
    .any(|part| low.contains(part))
}

fn line_is_refused(low: &str) -> bool {
    const PARTS: &[&str] = &[
        "no manifest request code was returned",
        "unable to download manifest",
        "insufficient privileges to get access token",
        "access token was rejected",
        "no valid depot key",
        "unable to get license list",
        "failed to request freeondemand license",
        "invalid depot key line",
        "no subscription",
        "not purchased",
        "does not own",
        "do not own",
        "missing licenses",
        "no license",
        "requires a license",
        "accessdenied",
        "unauthorized",
        "not available to this account",
        "not available for this account",
        "error 250",
        "anonymous",
    ];
    if PARTS.iter().any(|part| low.contains(part)) {
        return true;
    }
    [
        "encountered error manifest",
        "encountered error downloading manifest",
        "encountered error for manifest",
    ]
    .iter()
    .any(|part| low.contains(part))
}

fn line_is_credential(low: &str) -> bool {
    const PARTS: &[&str] = &[
        "no manifest request code was returned",
        "unable to download manifest",
        "insufficient privileges to get access token",
        "access token was rejected",
    ];
    if PARTS.iter().any(|part| low.contains(part)) {
        return true;
    }
    [
        "encountered manifest",
        "encountered downloading manifest",
        "encountered for manifest",
        "encountered error manifest",
        "encountered error downloading manifest",
        "encountered error for manifest",
    ]
    .iter()
    .any(|part| low.contains(part))
}

/// Port of `refused_a_credential` (`depotdownloader.py:1193`).
pub fn refused_a_credential(result: Value) -> Result<bool, String> {
    let Some(attrs) = attrs_or_self(&result, "DepotResult") else {
        return Ok(false);
    };
    let code = attrs.get("code").map(int_of).unwrap_or(0);
    if code == 0 {
        return Ok(false);
    }
    let Some(Value::Array(lines)) = attrs.get("all_lines") else {
        return Ok(false);
    };
    for line in lines {
        let text = text_of(line);
        let low = text.to_lowercase();
        if line_is_informational(&low) {
            continue;
        }
        if line_is_refused(&low) && line_is_credential(&low) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Port of `filtered_flags` (`depotdownloader.py:1641`).
pub fn filtered_flags(flags: Vec<String>) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    let mut index = 0usize;
    while index < flags.len() {
        let token = &flags[index];
        if !token.starts_with('-') {
            out.push(token.clone());
            index += 1;
            continue;
        }
        if KNOWN_FLAGS.iter().any(|flag| *flag == token.to_lowercase()) {
            out.push(token.clone());
            if index + 1 < flags.len() && !flags[index + 1].starts_with('-') {
                out.push(flags[index + 1].clone());
                index += 1;
            }
        } else {
            warn_py(&format!(
                "{token} is not an option this DepotDownloader build documents; not passing it"
            ));
        }
        index += 1;
    }
    Ok(out)
}
// ------------------------------------------------------- kept orchestration

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Program, Stdio}; // SPAWNS: DepotDownloader, steamcmd, dotnet, 7z/rar, as the original does
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Starts a child with no console window on Windows, so a GUI run does not
/// open a command prompt for every helper it starts.
fn no_window(command: Program) -> Program {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command = command;
        command.creation_flags(0x0800_0000);
        command
    }
    #[cfg(not(windows))]
    {
        command
    }
}

const STUCK_TIMEOUT_SECS: u64 = 120;
const CANCEL_POLL_MS: u64 = 250;
const REQUIRED_DOTNET: i64 = 9;

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn default_tools_dir() -> PathBuf {
    PathBuf::from(home_dir().unwrap_or_default())
        .join(".local")
        .join("share")
        .join("zakuro-cli")
        .join("tools")
}

fn default_root() -> PathBuf {
    PathBuf::from(home_dir().unwrap_or_default())
        .join(".local")
        .join("share")
        .join("zakuro-cli")
}

fn which(name: &str) -> Option<PathBuf> {
    if name.contains('/') || name.contains('\\') {
        let candidate = PathBuf::from(name);
        return candidate.is_file().then_some(candidate);
    }
    let path = std::env::var_os("PATH")?;
    let pathext: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
            .split(';')
            .map(str::trim)
            .filter(|ext| !ext.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        Vec::new()
    };
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        for ext in &pathext {
            let with_ext = dir.join(format!("{name}{ext}"));
            if with_ext.is_file() {
                return Some(with_ext);
            }
        }
    }
    None
}

const NOT_BINARY: &[&str] = &[
    ".py",
    ".pyc",
    ".pyo",
    ".pyw",
    ".txt",
    ".md",
    ".json",
    ".deps",
    ".config",
    ".sh",
    ".ps1",
    ".bat",
    ".cmd",
    ".yml",
    ".yaml",
    ".toml",
    ".cfg",
    ".ini",
    ".log",
    ".manifest",
    ".vdf",
    ".lua",
    ".spans",
    ".lock",
];

fn is_runnable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let low = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    !NOT_BINARY.iter().any(|ext| low.ends_with(ext))
}

/// Port of `locate` (`depotdownloader.py:406`). Returns `Err` when missing.
pub fn locate(explicit: &str) -> Result<PathBuf, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !explicit.is_empty() {
        candidates.push(PathBuf::from(expand_user(explicit)));
    }
    let env = std::env::var("ZC_DEPOTDOWNLOADER").unwrap_or_default();
    let env = env.trim();
    if !env.is_empty() {
        candidates.push(PathBuf::from(expand_user(env)));
    }
    candidates.push(default_tools_dir().join("DepotDownloader"));
    if let Some(home) = home_dir() {
        candidates.push(PathBuf::from(home).join(".local/bin/DepotDownloader"));
    }
    candidates.push(PathBuf::from("/usr/local/bin/DepotDownloader"));
    candidates.push(PathBuf::from("/opt/DepotDownloader"));
    for candidate in &candidates {
        if is_runnable_file(candidate) {
            return Ok(candidate.clone());
        }
    }
    for bare in ["DepotDownloader", "depotdownloader"] {
        if let Some(found) = which(bare)
            && is_runnable_file(&found)
        {
            return Ok(found);
        }
    }
    Err("DepotDownloaderMissing: DepotDownloader not found. Install it with `zaku steamcmd install --with-depotdownloader`, or point --depotdownloader / ZC_DEPOTDOWNLOADER at the binary.".to_string())
}

/// Port of `locate_any` (`depotdownloader.py:654`): the argv prefix to run.
pub fn locate_any(explicit: &str) -> Result<Vec<String>, String> {
    let dir = default_tools_dir();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !explicit.is_empty() {
        candidates.push(PathBuf::from(expand_user(explicit)));
    }
    let env = std::env::var("ZC_DEPOTDOWNLOADER").unwrap_or_default();
    let env = env.trim();
    if !env.is_empty() {
        candidates.push(PathBuf::from(expand_user(env)));
    }
    candidates.push(dir.join("DepotDownloaderMod.exe"));
    candidates.push(dir.join("DepotDownloaderMod.dll"));
    candidates.push(dir.join("DepotDownloader.exe"));
    candidates.push(dir.join("DepotDownloader.dll"));
    candidates.push(dir.join("DepotDownloader"));
    if let Some(home) = home_dir() {
        let local = PathBuf::from(&home).join(".local/bin");
        candidates.push(local.join("DepotDownloaderMod"));
        candidates.push(local.join("DepotDownloader"));
    }
    for candidate in &candidates {
        if !is_runnable_file(candidate) {
            continue;
        }
        let low = candidate.to_string_lossy().to_lowercase();
        let is_dll = low.ends_with(".dll");
        if is_dll {
            if which("dotnet").is_none() {
                continue;
            }
            let dotnet = PathBuf::from(home_dir().unwrap_or_default())
                .join(".dotnet")
                .join("dotnet");
            let exe = which("dotnet").unwrap_or(dotnet);
            return Ok(vec![
                exe.to_string_lossy().into_owned(),
                candidate.to_string_lossy().into_owned(),
            ]);
        }
        return Ok(vec![candidate.to_string_lossy().into_owned()]);
    }
    if let Some(path) = which("DepotDownloaderMod") {
        return Ok(vec![path.to_string_lossy().into_owned()]);
    }
    if let Some(path) = which("DepotDownloader") {
        return Ok(vec![path.to_string_lossy().into_owned()]);
    }
    Err(format!(
        "DepotDownloaderMissing: DepotDownloader not found. `zaku tools install` puts DepotDownloaderMod in {}; point --depotdownloader / ZC_DEPOTDOWNLOADER at the binary.",
        dir.display()
    ))
}

fn probe_flags(prefix: &[String]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for part in prefix {
        let path = PathBuf::from(part);
        if !path.is_file() {
            continue;
        }
        if let Ok(value) = flags_in_binary(path)
            && let Some(items) = value.as_array()
        {
            for item in items {
                if let Some(text) = item.as_str()
                    && !found.iter().any(|f| f == text)
                {
                    found.push(text.to_string());
                }
            }
        }
    }
    found
}

/// Port of `probe_version` (`depotdownloader.py:550`).
pub fn probe_version(exe: Option<Vec<String>>) -> VersionInfo {
    let prefix: Vec<String> = match exe {
        Some(list) if !list.is_empty() => list,
        _ => match locate_any("") {
            Ok(prefix) => prefix,
            Err(_) => return parse_version(None),
        },
    };
    let mut raw = String::new();
    let mut fork = false;
    let mut known = false;
    let mut via = String::new();
    for args in [["--version"], ["-version"]] {
        let mut argv = prefix.clone();
        argv.push(args[0].to_string());
        let Ok(output) = no_window(Program::new(&argv[0]))
            .args(&argv[1..])
            .stdin(Stdio::null())
            .output()
        else {
            continue;
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let blob = format!("{stdout}{stderr}");
        if blob.trim().is_empty() {
            continue;
        }
        raw = blob.trim().to_string();
        via = args[0].to_string();
        known = true;
        fork = blob.contains("DepotDownloaderMod")
            || blob.contains("DepotDownloader Mod")
            || prefix
                .iter()
                .any(|part| part.to_lowercase().contains("depotdownloadermod"));
        break;
    }
    let flags = probe_flags(&prefix);
    let attrs = serde_json::json!({
        "raw": raw,
        "fork": fork,
        "known": known,
        "via": via,
        "flags": flags,
    });
    parse_version(Some(
        &serde_json::json!({"$object": "Version", "attrs": attrs}),
    ))
}

/// Port of `dotnet_major` (`depotdownloader.py:751`).
pub fn dotnet_major() -> i64 {
    let Some(dotnet) = which("dotnet") else {
        return 0;
    };
    for args in [["--list-runtimes"], ["--info"], ["--version"]] {
        let Ok(output) = no_window(Program::new(&dotnet))
            .args(args)
            .stdin(Stdio::null())
            .output()
        else {
            continue;
        };
        let blob = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let mut best = 0i64;
        for line in blob.lines() {
            let trimmed = line.trim_start();
            if let Some(after) = trimmed.strip_prefix("Microsoft.NETCore.App") {
                if after.starts_with(char::is_whitespace)
                    && let Some(version) = after.split_whitespace().next()
                    && let Some(major) = version
                        .split('.')
                        .next()
                        .and_then(|p| p.parse::<i64>().ok())
                {
                    best = best.max(major);
                }
            }
        }
        if best > 0 {
            return best;
        }
        for line in blob.lines() {
            let trimmed = line.trim_start();
            let mut parts = trimmed.splitn(3, '.');
            let major = parts.next().unwrap_or("");
            let minor = parts.next().unwrap_or("");
            let rest = parts.next().unwrap_or("");
            if !major.is_empty()
                && !minor.is_empty()
                && !rest.is_empty()
                && major.chars().all(|c| c.is_ascii_digit())
                && minor.chars().all(|c| c.is_ascii_digit())
                && rest.chars().next().is_some_and(|c| c.is_ascii_digit())
                && let Ok(value) = major.parse::<i64>()
            {
                best = best.max(value);
                break;
            }
        }
        if best > 0 {
            return best;
        }
    }
    0
}

/// Port of `Version.describe` (`depotdownloader.py:351`).
impl VersionInfo {
    pub fn describe(&self) -> String {
        let first = self
            .raw
            .trim()
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        let head = if first.is_empty() {
            "version unknown".to_string()
        } else {
            first
        };
        if !self.known && self.flags.is_empty() {
            return format!("{head} (no probe answered; no optional flags)");
        }
        let tail = if self.known {
            if self.fork { "fork" } else { "upstream" }
        } else {
            "build unknown"
        };
        format!("{head} ({tail})")
    }
}

/// Port of `installed_version` (`depotdownloader.py:1944`).
pub fn installed_version(exe: Option<Vec<String>>) -> String {
    probe_version(exe).describe()
}

/// Port of `write_keys_file` (`depotdownloader.py:797`).
pub fn write_keys_file(path: PathBuf, lines: Vec<String>) -> Result<PathBuf, String> {
    let target = PathBuf::from(expand_user(&path.to_string_lossy()));
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("OSError: {err}"))?;
    }
    let mut text = String::new();
    for line in &lines {
        text.push_str(line);
        text.push('\n');
    }
    std::fs::write(&target, text).map_err(|err| format!("OSError: {err}"))?;
    Ok(target)
}

/// Port of `DepotResult` (`depotdownloader.py:1002`).
#[derive(Clone, Debug, Default)]
pub struct DepotResult {
    pub appid: i64,
    pub ok: bool,
    pub code: i32,
    pub cancelled: bool,
    pub stuck: bool,
    pub depots: Vec<i64>,
    pub manifests: std::collections::BTreeMap<i64, i64>,
    pub bytes_on_disk: i64,
    pub transferred: i64,
    pub seconds: f64,
    pub refused: String,
    pub tail: String,
    pub all_lines: Vec<String>,
    pub argv: Vec<String>,
    pub log_path: String,
}

impl DepotResult {
    pub fn to_dict(&self) -> Value {
        let manifests: serde_json::Map<String, Value> = self
            .manifests
            .iter()
            .map(|(k, v)| (k.to_string(), Value::from(*v)))
            .collect();
        serde_json::json!({
            "appid": self.appid,
            "ok": self.ok,
            "cancelled": self.cancelled,
            "stuck": self.stuck,
            "code": self.code,
            "depots": self.depots,
            "manifests": Value::Object(manifests),
            "bytes_on_disk": self.bytes_on_disk,
            "transferred": self.transferred,
            "seconds": (self.seconds * 10.0).round() / 10.0,
            "refused": self.refused,
            "tail": self.tail,
        })
    }
}

fn dir_size(path: &Path) -> i64 {
    let mut total = 0i64;
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            total += dir_size(&entry.path());
        } else {
            total += meta.len() as i64;
        }
    }
    total
}

/// Port of `_refusal` (`depotdownloader.py:1157`).
pub fn refusal(lines: &[String], returncode: i32) -> String {
    if returncode == 0 {
        return String::new();
    }
    for line in lines.iter().rev() {
        let low = line.to_lowercase();
        if line_is_refused(&low) && !line_is_informational(&low) {
            return line.trim().to_string();
        }
    }
    String::new()
}

/// Port of `_write_log` (`depotdownloader.py:1243`).
pub fn write_log(log_to: &str, blob: &str) -> String {
    if log_to.is_empty() {
        return String::new();
    }
    let path = PathBuf::from(expand_user(log_to));
    if let Some(parent) = path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        warn_py(&format!("could not write the DepotDownloader log: {err}"));
        return String::new();
    }
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| writeln!(file, "{blob}"))
    {
        Ok(()) => path.to_string_lossy().into_owned(),
        Err(err) => {
            warn_py(&format!("could not write the DepotDownloader log: {err}"));
            String::new()
        }
    }
}

fn terminate(child: &Arc<Mutex<Child>>) {
    if let Ok(mut guard) = child.lock() {
        let _ = guard.kill();
    }
}

/// Port of `_run_child` (`depotdownloader.py:1255`): one child, its output
/// collected line by line, stopped on cancel or after two quiet minutes.
pub fn run_child(
    argv: &[String],
    dest: &Path,
    cancel: Option<&dyn Fn() -> bool>,
    report: Option<&mut dyn FnMut(i64)>,
) -> Result<(Vec<String>, i32, i64, bool, bool), String> {
    let mut command = no_window(Program::new(&argv[0]));
    command
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|err| {
        format!(
            "DepotDownloaderMissing: cannot run {}: {err}",
            argv.first().map(String::as_str).unwrap_or("")
        )
    })?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stderr_reader = stderr.map(|err| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let mut reader = BufReader::new(err);
            let _ = reader.read_to_string(&mut text);
            text.lines()
                .map(|line| line.trim_end().to_string())
                .collect::<Vec<String>>()
        })
    });
    if let Some(probe) = cancel
        && probe()
    {
        let _ = child.kill();
    }
    let shared = Arc::new(Mutex::new(child));
    let stopped = Arc::new(AtomicBool::new(false));
    let stalled = Arc::new(AtomicBool::new(false));
    let last_activity = Arc::new(Mutex::new(Instant::now()));
    let watchdog = {
        let shared = Arc::clone(&shared);
        let stopped = Arc::clone(&stopped);
        let stalled = Arc::clone(&stalled);
        let last_activity = Arc::clone(&last_activity);
        std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                let quiet = last_activity
                    .lock()
                    .map(|t| t.elapsed().as_secs() >= STUCK_TIMEOUT_SECS)
                    .unwrap_or(false);
                if quiet {
                    stalled.store(true, Ordering::Relaxed);
                    warn_py(&format!(
                        "nothing produced for {STUCK_TIMEOUT_SECS}s -- no output and no new bytes. Stopping it; what it has written stays resumable and the depot is retried"
                    ));
                    terminate(&shared);
                    return;
                }
                std::thread::sleep(Duration::from_millis(CANCEL_POLL_MS));
            }
        })
    };
    let mut lines: Vec<String> = Vec::new();
    if let Some(out) = stdout {
        let reader = BufReader::new(out);
        for line in reader.lines() {
            let Ok(text) = line else {
                break;
            };
            let line = text.trim_end().to_string();
            lines.push(line);
            if let Ok(mut at) = last_activity.lock() {
                *at = Instant::now();
            }
            if lines.len() > 4000 {
                lines.drain(..2000);
            }
        }
    }
    let stderr_lines: Vec<String> = stderr_reader
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    if !stderr_lines.is_empty() {
        lines.extend(stderr_lines);
        if let Ok(mut at) = last_activity.lock() {
            *at = Instant::now();
        }
    }
    let code = {
        let mut guard = shared
            .lock()
            .map_err(|_| "RuntimeError: child lock poisoned".to_string())?;
        match guard.wait() {
            Ok(status) => status.code().unwrap_or(1),
            Err(err) => return Err(format!("OSError: {err}")),
        }
    };
    stopped.store(true, Ordering::Relaxed);
    let _ = watchdog.join();
    let size = dir_size(dest);
    if let Some(callback) = report {
        callback(size);
    }
    let was_cancelled = code != 0 && cancel.is_some_and(|probe| probe());
    let was_stalled = stalled.load(Ordering::Relaxed);
    Ok((lines, code, size, was_cancelled, was_stalled))
}

/// Options for the kept `download` entry point.
#[derive(Clone, Debug, Default)]
pub struct DownloadOptions {
    pub branch: String,
    pub exe: Option<Vec<String>>,
    pub max_threads: i64,
    pub validate: bool,
    pub filelist: String,
    pub language: String,
    pub log_to: String,
    pub estimate: i64,
    pub manifest_files: Option<Value>,
    pub keys_file: Option<PathBuf>,
    pub app_token: String,
    pub extra: Vec<String>,
}

/// Port of `download` (`depotdownloader.py:1058`).
pub fn download(
    appid: i64,
    depots: Vec<Value>,
    dest: PathBuf,
    opts: DownloadOptions,
    cancel: Option<&dyn Fn() -> bool>,
    report: Option<&mut dyn FnMut(i64)>,
) -> Result<DepotResult, String> {
    let dest = PathBuf::from(expand_user(&dest.to_string_lossy()));
    std::fs::create_dir_all(&dest).map_err(|err| format!("OSError: {err}"))?;
    let branch = if opts.branch.is_empty() {
        "public".to_string()
    } else {
        opts.branch.clone()
    };
    let prefix = match opts.exe.clone().filter(|list| !list.is_empty()) {
        Some(prefix) => prefix,
        None => locate_any("")?,
    };
    let version = probe_version(Some(prefix.clone()));
    if !version.raw.is_empty() {
        crate::port::note_py(&format!(
            "DepotDownloader: {}",
            version_describe(&version, &prefix)
        ));
    }
    let built = build_plan(
        appid,
        depots.clone(),
        dest.clone(),
        Some(branch.clone()),
        false,
        false,
        None,
        None,
    )?;
    let (chosen, skipped) = split_plan(&built);
    for reason in &skipped {
        crate::port::note_py(&format!("skipping {reason}"));
    }
    if chosen.is_empty() {
        return Err(format!(
            "ValueError: no depots to download for app {appid} on branch {branch:?}; run `zaku info {appid}` to see what it has"
        ));
    }
    let version_value = version_value(&version);
    let argv = build_argv(
        prefix,
        appid,
        chosen.clone(),
        dest.clone(),
        None,
        branch,
        opts.language.clone(),
        opts.max_threads,
        opts.validate,
        opts.filelist.clone(),
        opts.manifest_files.clone(),
        opts.keys_file.clone(),
        opts.app_token.clone(),
        Some(opts.extra.clone()),
        Some(version_value),
    )?;
    let started = now_secs();
    let (lines, returncode, final_size, was_cancelled, was_stalled) =
        run_child(&argv, &dest, cancel, report)?;
    let blob = lines.join("\n");
    let refused = refusal(&lines, returncode);
    let log_path = write_log(&opts.log_to, &blob);
    let mut depot_ids = Vec::new();
    let mut manifests = std::collections::BTreeMap::new();
    for depot in &chosen {
        let info = parse_depot(depot, "depot_id")?;
        depot_ids.push(info.depot_id);
        manifests.insert(info.depot_id, info.manifest_id);
    }
    let tail: Vec<String> = lines.iter().rev().take(25).rev().cloned().collect();
    let transferred = transferred_bytes(lines.clone()).unwrap_or(0);
    Ok(DepotResult {
        appid,
        ok: returncode == 0 && refused.is_empty() && !was_cancelled,
        code: returncode,
        cancelled: was_cancelled,
        stuck: was_stalled,
        depots: depot_ids,
        manifests,
        bytes_on_disk: final_size,
        transferred,
        seconds: now_secs() - started,
        refused,
        tail: tail.join("\n"),
        all_lines: lines,
        argv: redact(argv).unwrap_or_default(),
        log_path,
    })
}

fn split_plan(built: &Value) -> (Vec<Value>, Vec<String>) {
    if let Some(items) = built.get("$tuple").and_then(Value::as_array) {
        let chosen = items
            .first()
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let skipped = items
            .get(1)
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        return (chosen, skipped);
    }
    (Vec::new(), Vec::new())
}

fn version_value(version: &VersionInfo) -> Value {
    serde_json::json!({
        "$object": "Version",
        "attrs": {
            "raw": version.raw,
            "fork": version.fork,
            "known": version.known,
            "flags": version.flags,
            "thread_flag": version.thread_flag,
        }
    })
}

fn version_describe(version: &VersionInfo, prefix: &[String]) -> String {
    let name = if version.fork {
        "DepotDownloaderMod".to_string()
    } else {
        "DepotDownloader".to_string()
    };
    let first = version.raw.lines().next().unwrap_or("").trim();
    if first.is_empty() {
        format!(
            "{name} ({})",
            prefix.first().map(String::as_str).unwrap_or("")
        )
    } else {
        format!("{name}: {first}")
    }
}

/// Port of `download_depot` (`depotdownloader.py:1481`).
pub fn download_depot(
    appid: i64,
    depot: Value,
    dest: PathBuf,
    opts: DownloadOptions,
    manifest_file: Option<PathBuf>,
    cancel: Option<&dyn Fn() -> bool>,
    report: Option<&mut dyn FnMut(i64)>,
) -> Result<DepotResult, String> {
    let dest = PathBuf::from(expand_user(&dest.to_string_lossy()));
    std::fs::create_dir_all(&dest).map_err(|err| format!("OSError: {err}"))?;
    let info = parse_depot(&depot, "depot_id")?;
    let prefix = match opts.exe.clone().filter(|list| !list.is_empty()) {
        Some(prefix) => prefix,
        None => locate_any("")?,
    };
    let version = probe_version(Some(prefix.clone()));
    let manifest_files = manifest_file.map(|path| {
        let mut map = serde_json::Map::new();
        map.insert(
            info.depot_id.to_string(),
            Value::String(path.to_string_lossy().into_owned()),
        );
        Value::Object(map)
    });
    let argv = build_argv(
        prefix,
        appid,
        vec![depot.clone()],
        dest.clone(),
        None,
        String::new(),
        String::new(),
        opts.max_threads,
        opts.validate,
        String::new(),
        manifest_files,
        opts.keys_file.clone(),
        opts.app_token.clone(),
        Some(opts.extra.clone()),
        Some(version_value(&version)),
    )?;
    let started = now_secs();
    let (lines, returncode, final_size, was_cancelled, was_stalled) =
        run_child(&argv, &dest, cancel, report)?;
    let refused = refusal(&lines, returncode);
    let log_path = write_log(&opts.log_to, &lines.join("\n"));
    let tail: Vec<String> = lines.iter().rev().take(25).rev().cloned().collect();
    let transferred = transferred_bytes(lines.clone()).unwrap_or(0);
    let mut manifests = std::collections::BTreeMap::new();
    manifests.insert(info.depot_id, info.manifest_id);
    Ok(DepotResult {
        appid,
        ok: returncode == 0 && refused.is_empty() && !was_cancelled,
        code: returncode,
        cancelled: was_cancelled,
        stuck: was_stalled,
        depots: vec![info.depot_id],
        manifests,
        bytes_on_disk: final_size,
        transferred,
        seconds: now_secs() - started,
        refused,
        tail: tail.join("\n"),
        all_lines: lines,
        argv: redact(argv).unwrap_or_default(),
        log_path,
    })
}

/// Port of `verify` (`depotdownloader.py:1556`).
pub fn verify(
    dest: PathBuf,
    appid: i64,
    depots: Vec<Value>,
    branch: String,
    exe: Option<Vec<String>>,
) -> Result<bool, String> {
    let prefix = match exe {
        Some(list) if !list.is_empty() => list,
        _ => locate_any("")?,
    };
    let version = probe_version(Some(prefix.clone()));
    if !version_supports(&version, "-validate")? {
        crate::port::note_py(
            "this DepotDownloader build has no -validate; the only available check is the file count",
        );
        return Ok(false);
    }
    let result = download(
        appid,
        depots,
        dest,
        DownloadOptions {
            branch,
            exe: Some(prefix),
            validate: true,
            ..DownloadOptions::default()
        },
        None,
        None,
    )?;
    if !result.ok {
        warn_py(&format!(
            "validation did not pass: {}",
            if result.refused.is_empty() {
                format!("exit {}", result.code)
            } else {
                result.refused.clone()
            }
        ));
    }
    Ok(result.ok)
}

fn note_py(message: &str) {
    eprintln!("  .. {message}");
}

const SEVENZIP_PLACES: &[&str] = &[
    r"C:\Program Files\7-Zip\7z.exe",
    r"C:\Program Files (x86)\7-Zip\7z.exe",
    "/usr/local/bin/7z",
    "/usr/bin/7z",
    "/opt/homebrew/bin/7z",
    "/snap/bin/7z",
];

/// Port of `find_extractor` (`depotdownloader.py:1825`).
pub fn find_extractor() -> Result<String, String> {
    for name in ["7z", "7zz", "7za"] {
        if let Some(path) = which(name) {
            return Ok(path.to_string_lossy().into_owned());
        }
    }
    for place in SEVENZIP_PLACES {
        if Path::new(place).is_file() {
            return Ok((*place).to_string());
        }
    }
    for name in ["unrar", "bsdtar", "rar"] {
        if let Some(path) = which(name) {
            return Ok(path.to_string_lossy().into_owned());
        }
    }
    Err("RuntimeError: no program that can unpack a RAR was found. Install 7-Zip (7-zip.org), unrar, or bsdtar, and run this install again.".to_string())
}

/// Port of `_extract` (`depotdownloader.py:1873`): zip through the zip crate,
/// anything else through the extractor the host has.
pub fn extract_archive(archive: &Path, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|err| format!("OSError: {err}"))?;
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name.ends_with(".zip") {
        let file = std::fs::File::open(archive).map_err(|err| format!("OSError: {err}"))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|err| format!("RuntimeError: {err}"))?;
        for index in 0..zip.len() {
            let mut member = zip
                .by_index(index)
                .map_err(|err| format!("RuntimeError: {err}"))?;
            let enclosed = member.enclosed_name().ok_or_else(|| {
                "RuntimeError: archive member escapes the destination".to_string()
            })?;
            let target = dest.join(enclosed);
            if member.is_dir() {
                std::fs::create_dir_all(&target).map_err(|err| format!("OSError: {err}"))?;
                continue;
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|err| format!("OSError: {err}"))?;
            }
            let mut out =
                std::fs::File::create(&target).map_err(|err| format!("OSError: {err}"))?;
            std::io::copy(&mut member, &mut out).map_err(|err| format!("OSError: {err}"))?;
        }
        return Ok(());
    }
    let extractor = find_extractor()?;
    let low = extractor.to_lowercase();
    let argv: Vec<String> = if low.contains("7z") {
        vec![
            extractor,
            "x".into(),
            "-y".into(),
            format!("-o{}", dest.display()),
            archive.to_string_lossy().into_owned(),
        ]
    } else if low.ends_with("unrar") || low.ends_with("rar") {
        vec![
            extractor,
            "x".into(),
            "-y".into(),
            archive.to_string_lossy().into_owned(),
            format!("{}\\", dest.display()),
        ]
    } else {
        vec![
            extractor,
            "-xf".into(),
            archive.to_string_lossy().into_owned(),
            "-C".into(),
            dest.to_string_lossy().into_owned(),
        ]
    };
    let output = no_window(Program::new(&argv[0]))
        .args(&argv[1..])
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("OSError: {err}"))?;
    if !output.status.success() {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return Err(format!(
            "RuntimeError: extracting {} failed: {}",
            archive.display(),
            tail(&text, 3)
        ));
    }
    Ok(())
}

fn tail(output: &str, lines: usize) -> String {
    let kept: Vec<&str> = output
        .trim()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let start = kept.len().saturating_sub(lines);
    kept[start..].join(" | ")
}

fn github_asset(api: &str) -> Result<(String, String, String), String> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .proxy(ureq::Proxy::try_from_env())
        .tls_config(tls)
        .build();
    let agent: ureq::Agent = config.into();
    let response = agent
        .get(api)
        .header("User-Agent", "zakuro-cli")
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|err| format!("URLError: {err}"))?;
    let body = response
        .into_body()
        .read_to_string()
        .map_err(|err| format!("URLError: {err}"))?;
    let doc: Value = serde_json::from_str(&body).map_err(|err| format!("ValueError: {err}"))?;
    let version = doc
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let assets = doc
        .get("assets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut chosen: Option<(String, String)> = None;
    for asset in &assets {
        let name = asset.get("name").and_then(Value::as_str).unwrap_or("");
        let url = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .unwrap_or("");
        if url.is_empty() {
            continue;
        }
        let preferred = if cfg!(windows) {
            name.to_lowercase().ends_with(".rar") || name.to_lowercase().contains("win")
        } else {
            name.to_lowercase().contains("linux") || name.to_lowercase().ends_with(".rar")
        };
        if preferred || chosen.is_none() {
            chosen = Some((url.to_string(), name.to_string()));
            if preferred {
                break;
            }
        }
    }
    match chosen {
        Some((url, name)) => Ok((version, url, name)),
        None => Ok((version, String::new(), String::new())),
    }
}

fn fetch_to(url: &str, dest: &Path) -> Result<(), String> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(300)))
        .proxy(ureq::Proxy::try_from_env())
        .tls_config(tls)
        .build();
    let agent: ureq::Agent = config.into();
    let mut response = agent
        .get(url)
        .header("User-Agent", "zakuro-cli")
        .call()
        .map_err(|err| format!("URLError: {err}"))?;
    let mut out = std::fs::File::create(dest).map_err(|err| format!("OSError: {err}"))?;
    let mut reader = response.body_mut().as_reader();
    std::io::copy(&mut reader, &mut out).map_err(|err| format!("OSError: {err}"))?;
    Ok(())
}

fn copy_tree_files(staging: &Path, counts: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(staging).map_err(|err| format!("OSError: {err}"))?;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            copy_tree_files(&path, counts)?;
            continue;
        }
        let low = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if low.starts_with("depotdownloadermod.") || low.ends_with(".dll") {
            counts.push(path);
        }
    }
    Ok(())
}

/// Port of `install` (`depotdownloader.py:1718`).
pub fn install(target: Option<PathBuf>, fork: bool) -> Result<PathBuf, String> {
    let api = if fork {
        "https://api.github.com/repos/SteamAutoCracks/DepotDownloaderMod/releases/latest"
    } else {
        "https://api.github.com/repos/SteamRE/DepotDownloader/releases/latest"
    };
    let (version, url, name) = github_asset(api)?;
    if url.is_empty() {
        return Err(format!(
            "RuntimeError: could not find a download url in {api}"
        ));
    }
    let target = PathBuf::from(expand_user(
        &target.unwrap_or_else(default_tools_dir).to_string_lossy(),
    ));
    std::fs::create_dir_all(&target).map_err(|err| format!("OSError: {err}"))?;
    note_py(&format!(
        "downloading DepotDownloaderMod {version} ({name})"
    ));
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work = std::env::temp_dir().join(format!("zakuro-dd-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&work).map_err(|err| format!("OSError: {err}"))?;
    let archive = work.join(&name);
    fetch_to(&url, &archive)?;
    let staging = work.join("unpacked");
    extract_archive(&archive, &staging)?;
    let mut files: Vec<PathBuf> = Vec::new();
    copy_tree_files(&staging, &mut files)?;
    let mut core: Vec<PathBuf> = Vec::new();
    let mut deps: Vec<PathBuf> = Vec::new();
    for path in &files {
        let low = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if low.starts_with("depotdownloadermod.") {
            core.push(path.clone());
        } else {
            deps.push(path.clone());
        }
    }
    if core.is_empty() {
        let _ = std::fs::remove_dir_all(&work);
        return Err(format!(
            "RuntimeError: {name} contained nothing that looks like DepotDownloaderMod"
        ));
    }
    let wanted = if cfg!(windows) { ".exe" } else { ".dll" };
    let launcher = core
        .iter()
        .find(|p| {
            p.extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                == Some(wanted.to_string())
        })
        .or_else(|| {
            core.iter().find(|p| {
                matches!(
                    p.extension().map(|e| e.to_string_lossy().to_lowercase()),
                    Some(ref e) if e == "exe" || e == "dll"
                )
            })
        })
        .cloned()
        .ok_or_else(|| format!("RuntimeError: {name} has no DepotDownloaderMod.exe or .dll"))?;
    for path in core.iter().chain(deps.iter()) {
        let dest = target.join(path.file_name().unwrap_or_default());
        std::fs::copy(path, &dest).map_err(|err| format!("OSError: {err}"))?;
    }
    let installed = target.join(launcher.file_name().unwrap_or_default());
    if !installed
        .extension()
        .map(|e| e.to_string_lossy().eq_ignore_ascii_case("dll"))
        .unwrap_or(false)
        && which("dotnet").is_none()
    {
        let _ = which("dotnet");
    }
    let low = installed.to_string_lossy().to_lowercase();
    if low.ends_with(".dll") && which("dotnet").is_none() {
        warn_py(&format!(
            "DepotDownloaderMod is installed, but there is no `dotnet` on PATH to run it. Install the .NET {REQUIRED_DOTNET} runtime (dotnet/download) before downloading."
        ));
    }
    note_py(&format!(
        "installed {} (with {} files beside it)",
        installed.display(),
        core.len() + deps.len() - 1
    ));
    let _ = std::fs::remove_dir_all(&work);
    Ok(installed)
}

// ------------------------------------------------------------- tools.py

const STEAMCMD_URL: &str = "https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz";
const STEAMCMD_WINDOWS_URL: &str = "https://steamcdn-a.akamaihd.net/client/installer/steamcmd.zip";

/// Port of `steamcmd_binary` (`tools.py:256`).
pub fn steamcmd_binary() -> &'static str {
    if cfg!(windows) {
        "steamcmd.exe"
    } else {
        "steamcmd.sh"
    }
}

/// Port of `steamcmd.install_dir` used by `tools.py`.
pub fn steamcmd_install_dir() -> PathBuf {
    if let Ok(home) = std::env::var("ZC_HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(expand_user(home.trim()));
    }
    default_root().join("steamcmd")
}

/// Port of `steamcmd_dir` (`tools.py:226`).
pub fn steamcmd_dir(root: &str) -> PathBuf {
    if root.is_empty() {
        steamcmd_install_dir()
    } else {
        PathBuf::from(expand_user(root)).join("steamcmd")
    }
}

/// Port of `steamcmd_installed` (`tools.py:244`).
pub fn steamcmd_installed(root: &str) -> bool {
    steamcmd_dir(root).join(steamcmd_binary()).is_file()
}

fn run_quiet(argv: &[String], timeout_secs: u64) -> Result<(i32, String), String> {
    let mut child = no_window(Program::new(&argv[0]))
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("OSError: {err}"))?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(err) => return Err(format!("OSError: {err}")),
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|err| format!("OSError: {err}"))?;
    Ok((
        output.status.code().unwrap_or(1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    ))
}

/// Port of `steamcmd_ready` (`tools.py:122`): the self-install leaves one of
/// these markers behind. It does not run the binary.
pub fn steamcmd_ready(root: &str) -> bool {
    let home = steamcmd_dir(root);
    [
        "linux32/steamcmd",
        "linux64/steamcmd",
        "steamapps",
        "package",
    ]
    .iter()
    .any(|marker| home.join(marker).exists())
}

/// Port of `steamcmd.locate` (`steamcmd.py:238`), returning the message on failure.
fn steamcmd_locate() -> Result<PathBuf, String> {
    let windows = cfg!(windows);
    let here = steamcmd_install_dir();
    let mut candidates: Vec<PathBuf> = Vec::new();
    let env = std::env::var("ZC_STEAMCMD").unwrap_or_default();
    let env = env.trim();
    if !env.is_empty() {
        candidates.push(PathBuf::from(expand_user(env)));
    }
    let home = home_dir().map(PathBuf::from);
    if windows {
        candidates.push(here.join("steamcmd.exe"));
        candidates.push(here.join("windows").join("steamcmd.exe"));
        if let Some(home) = &home {
            candidates.push(home.join(".steam").join("steamcmd").join("steamcmd.exe"));
        }
    } else {
        candidates.push(here.join("steamcmd.sh"));
        if let Some(home) = &home {
            candidates.push(home.join(".steam").join("steamcmd").join("steamcmd.sh"));
            candidates.push(
                home.join(".local")
                    .join("share")
                    .join("Steam")
                    .join("steamcmd.sh"),
            );
        }
        candidates.push(PathBuf::from("/usr/local/bin/steamcmd"));
        candidates.push(PathBuf::from("/opt/steamcmd/steamcmd.sh"));
        candidates.push(PathBuf::from("/usr/games/steamcmd/steamcmd.sh"));
    }
    for candidate in &candidates {
        if !candidate.is_file() {
            continue;
        }
        if windows
            && candidate
                .extension()
                .map(|ext| !ext.to_string_lossy().eq_ignore_ascii_case("exe"))
                .unwrap_or(true)
        {
            continue;
        }
        return Ok(candidate.clone());
    }
    let found = if windows {
        which("steamcmd")
    } else {
        which("steamcmd").or_else(|| which("steamcmd.sh"))
    };
    if let Some(found) = found
        && found.is_file()
        && (!windows
            || found
                .extension()
                .map(|ext| ext.to_string_lossy().eq_ignore_ascii_case("exe"))
                .unwrap_or(false))
    {
        return Ok(found);
    }
    let looked: Vec<String> = candidates
        .iter()
        .map(|c| c.to_string_lossy().into_owned())
        .collect();
    Err(format!(
        "steamcmd not found. Looked in: {}{}. Install it (`zaku steamcmd install`), or point --steamcmd / ZC_STEAMCMD at one.{}",
        looked.join(", "),
        if windows { "" } else { ", $PATH" },
        if windows {
            ""
        } else {
            " On Windows only steamcmd.exe will do -- a steamcmd.sh beside a linux32/ is the Linux build and cannot run here."
        }
    ))
}

/// Python `f"{platform.system()} {platform.release()} ({platform.machine()})"`.
fn platform_string() -> String {
    let windows = cfg!(windows);
    let system = if windows {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "Darwin"
    } else if cfg!(target_os = "linux") {
        "Linux"
    } else {
        std::env::consts::OS
    };
    let release = if windows {
        let mut value = String::new();
        if let Ok(output) = no_window(Program::new("cmd"))
            .args(["/C", "ver"])
            .stdin(Stdio::null())
            .output()
        {
            let blob = String::from_utf8_lossy(&output.stdout);
            if let Some(after) = blob.split("Version ").nth(1) {
                let number = after
                    .split(&[']', '\r', '\n', ' '][..])
                    .next()
                    .unwrap_or("");
                let parts: Vec<&str> = number.split('.').collect();
                let major = parts
                    .first()
                    .and_then(|p| p.parse::<i64>().ok())
                    .unwrap_or(0);
                let build = parts
                    .get(2)
                    .and_then(|p| p.parse::<i64>().ok())
                    .unwrap_or(0);
                if build >= 22000 {
                    value = "11".to_string();
                } else if major == 10 {
                    value = "10".to_string();
                } else if major > 0 {
                    value = parts.first().unwrap_or(&"").to_string();
                }
            }
        }
        value
    } else {
        Program::new("uname")
            .arg("-r")
            .stdin(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    };
    let machine = match std::env::consts::ARCH {
        "x86_64" => {
            if windows {
                "AMD64"
            } else {
                "x86_64"
            }
        }
        "x86" => "x86",
        "aarch64" => {
            if windows {
                "ARM64"
            } else {
                "aarch64"
            }
        }
        other => other,
    };
    format!("{system} {release} ({machine})")
}

/// Python `f"{platform.python_version()} at {sys.executable}"`, taken from the
/// machine's Python when there is one.
fn python_string() -> String {
    let Some(exe) = which("python").or_else(|| which("python3")) else {
        return String::new();
    };
    // `which` builds the PATH extension from PATHEXT (`.EXE`); on Windows use
    // the on-disk name (`python.exe`) so the interpreter reports the same
    // `sys.executable` the Python original prints.
    let exe = if cfg!(windows) {
        let name = exe
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_lowercase();
        let actual = exe.parent().and_then(|dir| {
            std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
                let found = entry.file_name();
                (found.to_str()?.to_lowercase() == name).then(|| dir.join(found))
            })
        });
        actual.unwrap_or(exe)
    } else {
        exe
    };
    if let Ok(output) = no_window(Program::new(&exe))
        .args([
            "-c",
            "import platform, sys; print(f'{platform.python_version()} at {sys.executable}')",
        ])
        .stdin(Stdio::null())
        .output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !text.is_empty() {
            return text;
        }
    }
    let Ok(output) = no_window(Program::new(&exe))
        .arg("--version")
        .stdin(Stdio::null())
        .output()
    else {
        return String::new();
    };
    let blob = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = blob.trim();
    let version = text.strip_prefix("Python ").unwrap_or(text).trim();
    if version.is_empty() {
        return String::new();
    }
    format!("{version} at {}", exe.to_string_lossy())
}

/// Port of `_fetch` (`tools.py:414`).
fn tools_fetch(url: &str, dest: &Path) -> Result<(), String> {
    fetch_to(url, dest).map_err(|err| format!("URLError: {err}"))
}

/// Port of `install_steamcmd` (`tools.py:307`).
pub fn install_steamcmd(root: &str, force: bool) -> Result<PathBuf, String> {
    let dest = steamcmd_dir(root);
    let target = dest.join(steamcmd_binary());
    if target.is_file() && !force {
        note_py(&format!(
            "steamcmd already installed at {}",
            target.display()
        ));
        return Ok(target);
    }
    std::fs::create_dir_all(&dest).map_err(|err| format!("OSError: {err}"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work = std::env::temp_dir().join(format!("zakuro-steamcmd-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&work).map_err(|err| format!("OSError: {err}"))?;
    if cfg!(windows) {
        note_py(&format!(
            "downloading SteamCMD for Windows from Valve ({STEAMCMD_WINDOWS_URL})"
        ));
        let archive = work.join("steamcmd.zip");
        tools_fetch(STEAMCMD_WINDOWS_URL, &archive)?;
        extract_archive(&archive, &dest)?;
    } else {
        note_py(&format!("downloading SteamCMD from Valve ({STEAMCMD_URL})"));
        let archive = work.join("steamcmd_linux.tar.gz");
        tools_fetch(STEAMCMD_URL, &archive)?;
        extract_archive(&archive, &dest)?;
    }
    let _ = std::fs::remove_dir_all(&work);
    if !target.is_file() {
        return Err(format!(
            "RuntimeError: the SteamCMD archive did not contain {}",
            target.display()
        ));
    }
    note_py("running steamcmd once so it installs its own client; this takes a minute");
    let argv = vec![
        target.to_string_lossy().into_owned(),
        "-i".to_string(),
        "+quit".to_string(),
    ];
    match run_quiet(&argv, 600) {
        Ok((0, _)) => note_py(&format!("steamcmd ready at {}", target.display())),
        Ok((code, out)) => {
            warn_py(&format!(
                "steamcmd's first run exited {code}. It is unpacked and the next run will try again"
            ));
            let all: Vec<&str> = out.trim().lines().collect();
            let start = all.len().saturating_sub(5);
            for line in &all[start..] {
                warn_py(&format!("  {line}"));
            }
        }
        Err(err) => warn_py(&format!("steamcmd's first run failed: {err}")),
    }
    Ok(target)
}

/// Port of `Status` (`tools.py:85`).
#[derive(Clone, Debug, Default)]
pub struct ToolStatus {
    pub steamcmd: String,
    pub steamcmd_path: String,
    pub depotdownloader: String,
    pub depotdownloader_path: String,
    pub dotnet: String,
    pub platform: String,
    pub python: String,
    pub problems: Vec<String>,
    pub checked: bool,
}

impl ToolStatus {
    pub fn to_dict(&self) -> Value {
        serde_json::json!({
            "steamcmd": self.steamcmd,
            "steamcmd_path": self.steamcmd_path,
            "depotdownloader": self.depotdownloader,
            "depotdownloader_path": self.depotdownloader_path,
            "dotnet": self.dotnet,
            "platform": self.platform,
            "python": self.python,
            "ready_for_appinfo": self.steamcmd != "not installed",
            "ready_for_depots": self.depotdownloader != "not installed",
            "checked": self.checked,
            "problems": self.problems,
        })
    }
}

/// Port of `status` (`tools.py:147`).
pub fn status(root: &str, deep: bool) -> ToolStatus {
    let mut problems: Vec<String> = Vec::new();
    let mut st = ToolStatus {
        steamcmd: "not installed".to_string(),
        depotdownloader: "not installed".to_string(),
        platform: platform_string(),
        python: python_string(),
        checked: deep,
        ..ToolStatus::default()
    };
    match steamcmd_locate() {
        Ok(exe) => {
            st.steamcmd_path = exe.to_string_lossy().into_owned();
            if steamcmd_ready(root) {
                st.steamcmd = "ready".to_string();
            } else if deep {
                let argv = vec![
                    st.steamcmd_path.clone(),
                    "-i".to_string(),
                    "+quit".to_string(),
                ];
                match run_quiet(&argv, 600) {
                    Ok((0, _)) => st.steamcmd = "ready".to_string(),
                    Ok((code, out)) => {
                        st.steamcmd = format!("present but exits {code}");
                        let last = out.trim().lines().last().unwrap_or("(none)");
                        problems.push(format!(
                            "steamcmd is at {} but exits {code}. On Linux the usual cause is a missing 32-bit loader: apt install libc6-i386. Last line: {last}",
                            st.steamcmd_path
                        ));
                    }
                    Err(err) => {
                        st.steamcmd = "present but exits 1".to_string();
                        problems.push(format!(
                            "steamcmd is at {} but exits 1. On Linux the usual cause is a missing 32-bit loader: apt install libc6-i386. Last line: {err}",
                            st.steamcmd_path
                        ));
                    }
                }
            } else {
                st.steamcmd = "present, not yet self-installed".to_string();
                problems.push(format!(
                    "steamcmd is unpacked at {} but has not finished its own first-run install. `zaku tools install` completes it, or `zaku tools status --deep` to watch it happen.",
                    st.steamcmd_path
                ));
            }
        }
        Err(message) => problems.push(message),
    }
    match locate_any("") {
        Ok(prefix) => {
            st.depotdownloader_path = prefix.join(" ");
            st.depotdownloader = installed_version(Some(prefix));
        }
        Err(message) => problems.push(
            message
                .strip_prefix("DepotDownloaderMissing: ")
                .unwrap_or(&message)
                .to_string(),
        ),
    }
    let major = dotnet_major();
    st.dotnet = if major > 0 {
        format!("runtime {major} installed")
    } else {
        "not installed (only needed by a framework-dependent build)".to_string()
    };
    if major > 0 && major < REQUIRED_DOTNET {
        problems.push(format!(
            "DepotDownloaderMod needs .NET {REQUIRED_DOTNET} and this machine has {major}. It will not start until the runtime is updated -- dot.net/download"
        ));
        st.dotnet
            .push_str(&format!(", but DepotDownloaderMod needs {REQUIRED_DOTNET}"));
    }
    st.problems = problems;
    st
}

/// Port of `tools.install_all` (`tools.py:514`).
pub fn install_all(
    root: &str,
    steamcmd_too: bool,
    depotdownloader_too: bool,
    force: bool,
) -> Result<ToolStatus, String> {
    let mut problems: Vec<String> = Vec::new();
    if steamcmd_too {
        match install_steamcmd(root, force) {
            Ok(_) => {}
            Err(err) => {
                problems.push(format!("steamcmd: {err}"));
                warn_py(&format!("steamcmd install failed: {err}"));
            }
        }
    }
    if depotdownloader_too {
        let target = PathBuf::from(if root.is_empty() {
            default_root().to_string_lossy().into_owned()
        } else {
            expand_user(root)
        })
        .join("tools");
        match install(Some(target), true) {
            Ok(_) => {}
            Err(err) => {
                problems.push(format!("DepotDownloader: {err}"));
                warn_py(&format!("DepotDownloader install failed: {err}"));
            }
        }
    }
    let mut st = status(root, false);
    problems.extend(st.problems.clone());
    st.problems = problems;
    Ok(st)
}
