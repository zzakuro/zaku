//! Glue for `zaku search`: the store lookup runs on the ported `steamapi-rs`
//! query code, with its transport on ureq and its log lines on the same words
//! as `steamapi.py`.

use std::ffi::OsString;
use std::process::ExitCode;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use clap::ArgMatches;
use serde_json::{Map, Value};

use super::appinfo::{arg_error, help_for};
use super::common::{banner, note, out_text, py_json, rule, warn};

static LOG_LINES: OnceLock<Mutex<Vec<(String, String)>>> = OnceLock::new();

fn collect(level: &str, message: &str) {
    let prefix = match level {
        "warn" => "  !!",
        "error" => "  XX",
        _ => "  ..",
    };
    if super::common::sink_line(format!("{prefix} {message}")) {
        return;
    }
    if let Some(lines) = LOG_LINES.get()
        && let Ok(mut guard) = lines.lock()
    {
        guard.push((level.to_string(), message.to_string()));
    }
}

fn store_fetch(url: &str, timeout: i64) -> Option<String> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout.max(1) as u64)))
        .http_status_as_error(false)
        .proxy(ureq::Proxy::try_from_env())
        .tls_config(tls)
        .build();
    let client: ureq::Agent = config.into();
    let mut response = match client
        .get(url)
        .header("User-Agent", steamapi_rs::port::USER_AGENT)
        .header("Accept", "application/json,text/html")
        .call()
    {
        Ok(response) => response,
        Err(error) => {
            collect("warn", &format!("store request failed: {error}"));
            return None;
        }
    };
    let code = response.status().as_u16();
    if !(200..300).contains(&code) {
        collect("warn", &format!("store request failed: HTTP Error {code}"));
        return None;
    }
    let bytes = match response.body_mut().read_to_vec() {
        Ok(bytes) => bytes,
        Err(error) => {
            collect("warn", &format!("store request failed: {error}"));
            return None;
        }
    };
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Install the store transport and log sink for every command that looks a name
/// up (search, info, fix, autopatch).
pub(crate) fn install_transport() {
    let _ = LOG_LINES.get_or_init(|| Mutex::new(Vec::new()));
    steamapi_rs::port::set_logger(collect);
    steamapi_rs::port::set_fetcher(store_fetch);
}

pub(super) fn flush_log(quiet: bool) {
    if let Some(lines) = LOG_LINES.get()
        && let Ok(mut guard) = lines.lock()
    {
        for (level, message) in guard.drain(..) {
            if level == "warn" {
                warn(&message);
            } else {
                note(quiet, &message);
            }
        }
    }
}

/// Python `repr(text)` for the "nothing matched" line: single quotes unless the
/// text holds a single quote and no double quote.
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
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let mut query = String::new();
    let mut have_query = false;
    let mut limit: i64 = 8;
    let mut want_json = false;
    let mut quiet = false;

    let mut iter = matches
        .get_many::<OsString>("args")
        .into_iter()
        .flatten()
        .peekable();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        match text.as_str() {
            "-h" | "--help" => return help_for("search"),
            "--json" => want_json = true,
            "--quiet" => quiet = true,
            "--limit" => {
                let Some(value) = iter.next() else {
                    return arg_error("search", "argument --limit: expected one argument");
                };
                let raw = value.to_string_lossy();
                match raw.trim().parse::<i64>() {
                    Ok(number) => limit = number,
                    Err(_) => {
                        return arg_error(
                            "search",
                            &format!("argument --limit: invalid int value: '{}'", raw.trim()),
                        );
                    }
                }
            }
            other if other.starts_with("--limit=") => {
                let raw = &other["--limit=".len()..];
                match raw.trim().parse::<i64>() {
                    Ok(number) => limit = number,
                    Err(_) => {
                        return arg_error(
                            "search",
                            &format!("argument --limit: invalid int value: '{}'", raw.trim()),
                        );
                    }
                }
            }
            "--max-running" => {
                let Some(value) = iter.next() else {
                    return arg_error("search", "argument --max-running: expected one argument");
                };
                let raw = value.to_string_lossy();
                if raw.trim().parse::<i64>().is_err() {
                    return arg_error(
                        "search",
                        &format!(
                            "argument --max-running: invalid int value: '{}'",
                            raw.trim()
                        ),
                    );
                }
            }
            other if other.starts_with("--max-running=") => {
                let raw = &other["--max-running=".len()..];
                if raw.trim().parse::<i64>().is_err() {
                    return arg_error(
                        "search",
                        &format!(
                            "argument --max-running: invalid int value: '{}'",
                            raw.trim()
                        ),
                    );
                }
            }
            other if other.starts_with('-') => {
                return arg_error("search", &format!("unrecognized arguments: {other}"));
            }
            other => {
                if have_query {
                    return arg_error("search", &format!("unrecognized arguments: {other}"));
                }
                have_query = true;
                query = other.to_string();
            }
        }
    }
    if !have_query {
        return arg_error("search", "the following arguments are required: query");
    }

    install_transport();

    let results = match steamapi_rs::port::search(query.clone(), limit) {
        Ok(rows) => rows,
        Err(message) => {
            banner(quiet);
            rule(quiet, "searching");
            flush_log(quiet);
            super::common::error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
            return ExitCode::from(1);
        }
    };

    banner(quiet);
    rule(quiet, "searching");
    flush_log(quiet);

    if results.is_empty() {
        warn(&format!("nothing on the store matched {}", py_repr(&query)));
        if want_json {
            out_text("[]");
        }
        return ExitCode::from(1);
    }

    let mut doc: Vec<Value> = Vec::new();
    for info in &results {
        let attrs = info.get("attrs").and_then(Value::as_object);
        let appid = attrs
            .and_then(|a| a.get("appid"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let name = attrs
            .and_then(|a| a.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let kind = attrs
            .and_then(|a| a.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let is_free = attrs
            .and_then(|a| a.get("is_free"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let marker = if is_free { "  (free)" } else { "" };
        note(quiet, &format!("{appid:>9}  {name}{marker}"));
        let mut row = Map::new();
        row.insert("appid".into(), Value::from(appid));
        row.insert("name".into(), Value::String(name));
        row.insert("type".into(), Value::String(kind));
        row.insert("free".into(), Value::Bool(is_free));
        doc.push(Value::Object(row));
    }

    if want_json {
        let mut text = String::new();
        py_json(&Value::Array(doc), 2, 0, &mut text);
        out_text(&text);
    }
    ExitCode::SUCCESS
}
