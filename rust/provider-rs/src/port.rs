//! The Rust port of `provider.py`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

use serde_json::{Value, json};

const RYUU_KEY_ENV: &str = "ZY_RYUU_KEY";
const HUBCAP_KEY_ENV: &str = "ZY_HUBCAP_KEY";
const RYUU_KEY_FILE: &str = "ryuu-key";
const HUBCAP_KEY_FILE: &str = "hubcap-key";

/// A provider chosen by `get`. The provider classes stay in Python, so values of this type are
/// handed back by constructing the matching `provider` class in the bindings.
pub enum ProviderInstance {
    Ryuu { key: String },
    Hubcap { key: String },
    Local,
}

/// Port of `get` (`provider.py:663`).
///
/// `spec` defaults to `""` in the source; an explicit `None` and an omitted argument both mean
/// the same as `""`.
pub fn get(spec: Option<String>) -> Result<ProviderInstance, String> {
    let name = spec.unwrap_or_default().trim().to_lowercase();

    if name == "local" {
        return Ok(ProviderInstance::Local);
    }

    if name == "ryuu" {
        let key = ryuu_key();
        if key.is_empty() {
            return Err(
                "provider.ProviderUnavailable: ryuu needs a key: set ZY_RYUU_KEY".to_string(),
            );
        }
        return Ok(ProviderInstance::Ryuu { key });
    }

    if name == "hubcap" {
        let key = hubcap_key();
        if key.is_empty() {
            return Err(
                "provider.ProviderUnavailable: hubcap needs a key: set ZY_HUBCAP_KEY".to_string(),
            );
        }
        return Ok(ProviderInstance::Hubcap { key });
    }

    if !name.is_empty() {
        return Err(format!(
            "provider.ProviderUnavailable: unknown provider {}; known: local, ryuu, hubcap",
            py_repr_str(&name)
        ));
    }

    let key = ryuu_key();
    if !key.is_empty() {
        return Ok(ProviderInstance::Ryuu { key });
    }
    let key = hubcap_key();
    if !key.is_empty() {
        return Ok(ProviderInstance::Hubcap { key });
    }
    Ok(ProviderInstance::Local)
}

/// Port of `list_providers` (`provider.py:697`). The Hubcap quota string asks
/// the service for today's allowance when a key is configured; a failure is
/// silently empty, as in the original.
pub fn list_providers() -> Result<Vec<Value>, String> {
    let hubcap = hubcap_key();
    let quota = if hubcap.is_empty() {
        String::new()
    } else {
        crate::fetch::Hubcap::new(&hubcap).quota()
    };
    Ok(vec![
        json!({
            "name": "ryuu",
            "configured": !ryuu_key().is_empty(),
            "quota": ""
        }),
        json!({
            "name": "hubcap",
            "configured": !hubcap.is_empty(),
            "quota": quota
        }),
        json!({
            "name": "local",
            "configured": false,
            "quota": ""
        }),
    ])
}

/// `fixauth.ryuu_key()`: `ZY_RYUU_KEY`, then the stored file.
pub(crate) fn ryuu_key() -> String {
    let from_env = env_key(RYUU_KEY_ENV);
    if !from_env.is_empty() {
        return from_env;
    }
    stored_key(RYUU_KEY_FILE)
}

/// `fixauth.hubcap_key()`: `ZY_HUBCAP_KEY`, then the stored file.
pub(crate) fn hubcap_key() -> String {
    let from_env = env_key(HUBCAP_KEY_ENV);
    if !from_env.is_empty() {
        return from_env;
    }
    stored_key(HUBCAP_KEY_FILE)
}

fn env_key(name: &str) -> String {
    match std::env::var(name) {
        Ok(value) => value.trim().to_string(),
        Err(_) => String::new(),
    }
}

/// `fixauth.load_ryuu_key` / `load_hubcap_key`: the stored API key, or `""`. Never raises.
fn stored_key(file: &str) -> String {
    let Some(home) = home_dir() else {
        return String::new();
    };
    let path = std::path::Path::new(&home)
        .join(".local")
        .join("share")
        .join("zaku")
        .join(file);
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(_) => return String::new(),
    };
    let raw: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => return String::new(),
    };
    match raw.get("value").and_then(Value::as_str) {
        Some(token) => token.trim().to_string(),
        None => String::new(),
    }
}

fn home_dir() -> Option<String> {
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let text = profile.to_string_lossy().into_owned();
            if !text.is_empty() {
                return Some(text);
            }
        }
        let drive = std::env::var_os("HOMEDRIVE")?;
        let path = std::env::var_os("HOMEPATH")?;
        let mut joined = drive.to_string_lossy().into_owned();
        joined.push_str(&path.to_string_lossy());
        Some(joined)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(|home| home.to_string_lossy().into_owned())
    }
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
            | 0x08E2
            | 0x180E
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x0600..=0x0605
            | 0x0890..=0x0891
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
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
    fn get_local_is_case_and_space_insensitive() {
        assert!(matches!(
            get(Some(" Local \t".to_string())).unwrap(),
            ProviderInstance::Local
        ));
    }

    #[test]
    fn get_none_acts_like_empty() {
        let omitted = get(None);
        let empty = get(Some(String::new()));
        assert_eq!(
            matches!(omitted, Ok(ProviderInstance::Local)),
            matches!(empty, Ok(ProviderInstance::Local))
        );
    }

    #[test]
    fn get_unknown_names_the_provider() {
        let err = get(Some("nope".to_string())).err().unwrap();
        assert_eq!(
            err,
            "provider.ProviderUnavailable: unknown provider 'nope'; known: local, ryuu, hubcap"
        );
    }

    #[test]
    fn repr_quotes_like_python() {
        assert_eq!(py_repr_str("plain"), "'plain'");
        assert_eq!(py_repr_str("a'b"), "\"a'b\"");
        assert_eq!(py_repr_str("a\"b"), "'a\"b'");
        assert_eq!(py_repr_str("a'\"b"), "'a\\'\"b'");
        assert_eq!(py_repr_str("line1\nline2"), "'line1\\nline2'");
        assert_eq!(py_repr_str("日本語"), "'日本語'");
        assert_eq!(py_repr_str("a\u{a0}b"), "'a\\xa0b'");
        assert_eq!(py_repr_str("\u{1f600}"), "'\u{1f600}'");
    }
}
