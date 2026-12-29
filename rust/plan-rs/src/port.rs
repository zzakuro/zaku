//! The Rust port of `plan.py`.

#![forbid(unsafe_code)]

use serde_json::{Value, json};

const PLATFORM_TAGS: &[(&str, &[&str])] = &[
    ("windows", &["[win]", "[win32]", "[win64]", "[windows]"]),
    ("linux", &["[linux]", "[steamos]", "[linux64]"]),
    ("macos", &["[mac osx]", "[macosx]", "[macos]", "[mac]"]),
];

const BARE_PLATFORM_TOKENS: &[(&str, &[&str])] = &[
    ("windows", &["win", "win32", "win64", "windows"]),
    ("linux", &["linux", "linux64", "steamos"]),
    ("macos", &["mac", "mac64", "macos", "macosx", "osx"]),
];

const FIRST_APP_DEPOT: i64 = 1000;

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

const FOREIGN_SUFFIXES: &[(&str, &[&str])] = &[("linux", &[".so"]), ("macos", &[".dylib", ".nib"])];
const FOREIGN_SEGMENT_SUFFIXES: &[(&str, &[&str])] = &[("macos", &[".app", ".bundle"])];
const FOREIGN_SEGMENT_PAIRS: &[(&str, &[(&str, &str)])] = &[("macos", &[("contents", "macos")])];

const CONTENT: &str = "content";
const LANGUAGE: &str = "language";
const RUNTIME: &str = "runtime";
const UNKNOWN: &str = "unknown";

/// Port of `human_size` (`plan.py:304`).
pub fn human_size(count: i64) -> Result<String, String> {
    if count <= 0 {
        return Ok("0 B".to_string());
    }
    let mut value = count as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if value < 1024.0 || unit == "TB" {
            return Ok(if unit != "B" {
                format!("{value:.1} {unit}")
            } else {
                format!("{} B", value as i64)
            });
        }
        value /= 1024.0;
    }
    Ok(format!("{count} B"))
}

fn platform_tags(target: &str) -> Option<&'static [&'static str]> {
    PLATFORM_TAGS
        .iter()
        .find(|(name, _)| *name == target)
        .map(|(_, tags)| *tags)
}

fn oslist_alias(token: &str) -> Option<&'static str> {
    match token {
        "windows" | "win" | "win32" | "win64" => Some("windows"),
        "linux" | "linux32" | "linux64" => Some("linux"),
        "macos" | "macosx" | "osx" | "mac" | "mac64" => Some("macos"),
        _ => None,
    }
}

fn normalize_oslist(value: &str) -> String {
    let lowered = value.to_lowercase().replace('+', " ");
    let mut folded: Vec<&'static str> = Vec::new();
    for chunk in lowered.split(',') {
        for token in chunk.split_whitespace() {
            if let Some(canonical) = oslist_alias(token)
                && !folded.contains(&canonical)
            {
                folded.push(canonical);
            }
        }
    }
    folded.join(",")
}

fn tokens(name: &str) -> Vec<String> {
    let lowered = name.to_lowercase();
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in lowered.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            current.push(ch);
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn verdict(ours: &[String], theirs: &[(String, String)], target: &str) -> (Option<bool>, String) {
    if !ours.is_empty() && !theirs.is_empty() {
        return (
            Some(true),
            format!("named {} and {}; kept for {target}", ours[0], theirs[0].1),
        );
    }
    if !ours.is_empty() {
        return (Some(true), format!("named {}", ours[0]));
    }
    if !theirs.is_empty() {
        return (Some(false), format!("named {}; not {target}", theirs[0].1));
    }
    (None, String::new())
}

fn tuple(value: bool, why: String) -> Value {
    json!({"$tuple": [value, why]})
}

/// Port of `os_matches` (`plan.py:344`).
pub fn os_matches(oslist: String, name: String, target: String) -> Result<Value, String> {
    if platform_tags(&target).is_none() {
        return Ok(tuple(
            true,
            format!("unknown target {}; not filtering", py_repr_str(&target)),
        ));
    }

    let listing = normalize_oslist(&oslist);
    if !listing.is_empty() {
        if listing.split(',').any(|token| token == target.as_str()) {
            return Ok(tuple(true, format!("oslist has {target}")));
        }
        return Ok(tuple(
            false,
            format!(
                "oslist is {} and does not have {target}",
                py_repr_str(&listing)
            ),
        ));
    }

    let lowered = name.to_lowercase();
    let ours: Vec<String> = platform_tags(&target)
        .unwrap_or_default()
        .iter()
        .filter(|tag| lowered.contains(**tag))
        .map(|tag| tag.to_string())
        .collect();
    let theirs: Vec<(String, String)> = PLATFORM_TAGS
        .iter()
        .filter(|(os_name, _)| *os_name != target)
        .flat_map(|(os_name, tags)| {
            tags.iter()
                .filter(|tag| lowered.contains(**tag))
                .map(move |tag| (os_name.to_string(), tag.to_string()))
        })
        .collect();
    let (keep, why) = verdict(&ours, &theirs, &target);
    if let Some(keep) = keep {
        return Ok(tuple(keep, why));
    }

    let words = tokens(&name);
    let ours: Vec<String> = BARE_PLATFORM_TOKENS
        .iter()
        .find(|(os_name, _)| *os_name == target)
        .map(|(_, values)| {
            values
                .iter()
                .filter(|tok| words.iter().any(|w| w == *tok))
                .map(|tok| tok.to_string())
                .collect()
        })
        .unwrap_or_default();
    let theirs: Vec<(String, String)> = BARE_PLATFORM_TOKENS
        .iter()
        .filter(|(os_name, _)| *os_name != target)
        .flat_map(|(os_name, values)| {
            values
                .iter()
                .filter(|tok| words.iter().any(|w| w == *tok))
                .map(move |tok| (os_name.to_string(), tok.to_string()))
        })
        .collect();
    let (keep, why) = verdict(&ours, &theirs, &target);
    if let Some(keep) = keep {
        return Ok(tuple(keep, why));
    }

    Ok(tuple(
        true,
        "no oslist and no platform tag; kept".to_string(),
    ))
}

/// Port of `os_evidence_of` (`plan.py:396`).
pub fn os_evidence_of(oslist: String, name: String) -> Result<String, String> {
    if !oslist.trim().is_empty() {
        return Ok("oslist".to_string());
    }
    let lowered = name.to_lowercase();
    if PLATFORM_TAGS
        .iter()
        .any(|(_, tags)| tags.iter().any(|tag| lowered.contains(*tag)))
    {
        return Ok("name".to_string());
    }
    let words = tokens(&name);
    if BARE_PLATFORM_TOKENS.iter().any(|(_, values)| {
        values
            .iter()
            .any(|tok| words.iter().any(|word| word == tok))
    }) {
        return Ok("name".to_string());
    }
    Ok("none".to_string())
}

fn foreign_hit(path: &str, target: &str) -> String {
    let lowered = path.to_lowercase();
    for (owner, suffixes) in FOREIGN_SUFFIXES {
        if *owner == target {
            continue;
        }
        for suffix in *suffixes {
            if lowered.ends_with(suffix) {
                return (*suffix).to_string();
            }
        }
    }
    for (owner, shapes) in FOREIGN_SEGMENT_SUFFIXES {
        if *owner == target {
            continue;
        }
        for shape in *shapes {
            if lowered.split('/').any(|part| part.ends_with(shape)) {
                return format!("*{shape}/");
            }
        }
    }
    for (owner, pairs) in FOREIGN_SEGMENT_PAIRS {
        if *owner == target {
            continue;
        }
        let parts: Vec<&str> = lowered.split('/').collect();
        for (first, second) in *pairs {
            if parts
                .windows(2)
                .any(|window| window[0] == *first && window[1] == *second)
            {
                return format!("{first}/{second}");
            }
        }
    }
    String::new()
}

fn own_executable(path: &str, target: &str) -> bool {
    let lowered = path.to_lowercase();
    let parts: Vec<&str> = lowered.split('/').collect();
    let root = parts.len() == 1;
    let first = parts.first().copied().unwrap_or("");
    if target == "windows" {
        // A Windows executable counts anywhere outside a macOS bundle: many
        // games keep it in a subfolder (Ren'Py's `Game-1.2/Game.exe`, Unreal's
        // `Binaries/Win64/...`). A `.dll` alone counts only at the root, because
        // Unity's Linux and macOS depots carry `.dll` files under Managed/ or
        // inside `.app/`.
        let in_bundle = parts
            .iter()
            .any(|part| part.ends_with(".app") || part.ends_with(".bundle"));
        if !in_bundle && lowered.ends_with(".exe") {
            return true;
        }
        return root && first.ends_with(".dll");
    }
    if target == "linux" {
        return root
            && (first.ends_with(".x86") || first.ends_with(".x86_64") || !first.contains('.'));
    }
    let root_mac = root && (first.ends_with(".app") || first.ends_with(".bundle"));
    if parts.len() >= 3 {
        for index in 0..parts.len() - 2 {
            if (parts[index].ends_with(".app") || parts[index].ends_with(".bundle"))
                && parts[index + 1] == "contents"
                && parts[index + 2] == "macos"
            {
                return true;
            }
        }
    }
    root_mac
}

/// Port of `platform_from_listing` (`plan.py:544`).
pub fn platform_from_listing(paths: Vec<String>, target: String) -> Result<Value, String> {
    if platform_tags(&target).is_none() {
        return Ok(tuple(false, String::new()));
    }
    if paths.is_empty() {
        return Ok(tuple(false, String::new()));
    }

    let mut foreign = String::new();
    let mut own = String::new();
    for path in &paths {
        if foreign.is_empty() {
            foreign = foreign_hit(path, &target);
        }
        if own.is_empty() && own_executable(path, &target) {
            own = path.clone();
        }
        if !foreign.is_empty() && !own.is_empty() {
            break;
        }
    }
    if foreign.is_empty() {
        return Ok(tuple(false, String::new()));
    }
    if !own.is_empty() {
        return Ok(tuple(
            false,
            format!("manifest carries {foreign} but also {own}, which is {target}'s; kept"),
        ));
    }
    Ok(tuple(
        true,
        format!("manifest carries {foreign} and no {target} executable; not {target}"),
    ))
}

fn looks_like_language(name: &str) -> bool {
    let lowered = name.to_lowercase();
    if lowered.is_empty() {
        return false;
    }
    LANGUAGE_WORDS.iter().any(|word| lowered.contains(word))
}

/// Port of `classify` (`plan.py:603`).
///
/// `pinned` defaults to `False`, `language` to `""`, and `content_below` to `False`.
pub fn classify(
    depot_id: i64,
    oslist: String,
    name: String,
    pinned: bool,
    language: String,
    content_below: bool,
) -> Result<String, String> {
    if (1..=6).contains(&depot_id) {
        return Ok(RUNTIME.to_string());
    }
    if !language.is_empty() || looks_like_language(&name) {
        return Ok(LANGUAGE.to_string());
    }
    if !oslist.is_empty() || !name.is_empty() {
        return Ok(CONTENT.to_string());
    }
    if depot_id < FIRST_APP_DEPOT {
        if content_below {
            return Ok(CONTENT.to_string());
        }
        return Ok(if pinned { UNKNOWN } else { RUNTIME }.to_string());
    }
    Ok(UNKNOWN.to_string())
}

/// CPython `repr()` of a `str`: single quotes unless that needs escaping and double quotes do not;
/// printable characters are kept as written, the rest escaped the way `unicode_repr` does.
fn py_repr_str(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if !py_printable(c) => {
                let code = c as u32;
                if code < 0x100 {
                    out.push_str(&format!("\\x{code:02x}"));
                } else if code < 0x10000 {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    out.push_str(&format!("\\U{code:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// `str.isprintable()` for one character: false for the Unicode categories Cc, Cf, Cs, Co, Cn,
/// Zl, Zp and Zs other than the ASCII space.
fn py_printable(ch: char) -> bool {
    if ch == ' ' {
        return true;
    }
    if ch.is_control() || ch.is_whitespace() {
        return false;
    }
    let code = ch as u32;
    !matches!(
        code,
        0x00AD
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0xE000..=0xF8FF
            | 0xFDD0..=0xFDEF
            | 0x110BD
            | 0x110CD
            | 0x0600..=0x0605
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0000..=0xE007F
            | 0xE01F0..=0xE0FFF
            | 0xF0000..=0xFFFFD
            | 0x100000..=0x10FFFD
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_size_units() {
        assert_eq!(human_size(0).unwrap(), "0 B");
        assert_eq!(human_size(1024).unwrap(), "1.0 KB");
        assert_eq!(human_size(2147483647).unwrap(), "2.0 GB");
    }

    #[test]
    fn os_matches_target_and_name() {
        let got = os_matches(
            "windows,osx".to_string(),
            String::new(),
            "macos".to_string(),
        )
        .unwrap();
        assert_eq!(got, json!({"$tuple": [true, "oslist has macos"]}));
        let got = os_matches(
            String::new(),
            "Linux Depot".to_string(),
            "windows".to_string(),
        )
        .unwrap();
        assert_eq!(got, json!({"$tuple": [false, "named linux; not windows"]}));
    }

    #[test]
    fn listing_finds_foreign_and_own() {
        let got = platform_from_listing(
            vec!["Foo/Data/x86_64/libc++.so".to_string()],
            "windows".to_string(),
        )
        .unwrap();
        assert_eq!(
            got,
            json!({"$tuple": [true, "manifest carries .so and no windows executable; not windows"]})
        );
    }

    #[test]
    fn listing_keeps_a_subfolder_windows_exe_beside_a_mac_bundle() {
        // Class of '09: one depot carrying the macOS .app bundle and the
        // Windows build in a Ren'Py folder one level down.
        let got = platform_from_listing(
            vec![
                "Class_Of_09-1.2/Class_Of_09.app/Contents/MacOS/Class Of 09".to_string(),
                "Class_Of_09-1.2/Class_Of_09.exe".to_string(),
            ],
            "windows".to_string(),
        )
        .unwrap();
        assert_eq!(
            got,
            json!({"$tuple": [false, "manifest carries *.app/ but also Class_Of_09-1.2/Class_Of_09.exe, which is windows's; kept"]})
        );

        // A Unity Linux depot (Managed/*.dll, .so) and a macOS depot (.dll only
        // inside the bundle) stay foreign for Windows.
        let linux = platform_from_listing(
            vec![
                "Game/Game_Data/Managed/Assembly-CSharp.dll".to_string(),
                "Game/Game_Data/x86_64/libc++.so".to_string(),
            ],
            "windows".to_string(),
        )
        .unwrap();
        assert_eq!(linux["$tuple"][0], json!(true));
        let mac = platform_from_listing(
            vec![
                "Game.app/Contents/MacOS/Game".to_string(),
                "Game.app/Contents/Resources/Managed/Assembly-CSharp.dll".to_string(),
            ],
            "windows".to_string(),
        )
        .unwrap();
        assert_eq!(mac["$tuple"][0], json!(true));
    }
}
