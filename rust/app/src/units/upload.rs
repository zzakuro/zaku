//! Glue for `zaku upload`: list the supported hosts, ask whether they are up,
//! and plan or attempt a send.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use clap::ArgMatches;
use serde_json::Value;

use super::common::{env_str, error, note, out_text, py_json, rule, warn};
use super::fix::{parse_int_arg, show_help, unrecognized, usage_error};

fn plain_error(message: &str) -> String {
    for prefix in ["upload.Refused: ", "ValueError: ", "OSError: "] {
        if let Some(rest) = message.strip_prefix(prefix) {
            return rest.to_string();
        }
    }
    message.to_string()
}

fn text_field(row: &Value, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn age_text(seconds: i64) -> String {
    if seconds < 0 {
        return String::new();
    }
    if seconds < 90 {
        format!("{seconds}s")
    } else if seconds < 5400 {
        format!("{}m", seconds / 60)
    } else if seconds < 172800 {
        format!("{}h", seconds / 3600)
    } else {
        format!("{}d", seconds / 86400)
    }
}

/// `Liveness.describe()` from the port's `Liveness` marker attrs.
fn liveness_text(attrs: &Value) -> String {
    let state = text_field(attrs, "state");
    let reason = text_field(attrs, "reason");
    if state == "unknown" {
        return if reason.is_empty() {
            "unknown".to_string()
        } else {
            format!("unknown: {reason}")
        };
    }
    let age = attrs.get("age").and_then(Value::as_i64).unwrap_or(-1);
    let when = if age >= 0 {
        format!(", checked {} ago", age_text(age))
    } else {
        String::new()
    };
    if state == "up" {
        let response_ms = attrs
            .get("response_ms")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let took = if response_ms != 0 {
            format!("answered in {response_ms} ms")
        } else {
            "answered".to_string()
        };
        return format!("{took}{when}");
    }
    format!(
        "offline at the last check{when}: {}",
        if reason.is_empty() {
            "no reason given"
        } else {
            reason.as_str()
        }
    )
}

pub(crate) fn upload_token(explicit: &str) -> String {
    if !explicit.is_empty() {
        return explicit.to_string();
    }
    let env = env_str("ZAKU_UPLOAD_TOKEN");
    if !env.trim().is_empty() {
        return env.trim().to_string();
    }
    fixauth_rs::port::load_upload_token(Value::String(String::new())).unwrap_or_default()
}

pub(crate) fn warn_upload_keys(hosts: &str, token: &str) {
    if !token.is_empty() {
        return;
    }
    let Ok(picked) = upload_rs::port::wanted(Value::String(hosts.to_string())) else {
        return;
    };
    for host in picked {
        let attrs = host.get("attrs").cloned().unwrap_or(Value::Null);
        if attrs.get("needs_key").and_then(Value::as_bool) == Some(true) {
            let key = text_field(&attrs, "key");
            warn(&format!(
                "{key} needs a key and none is stored, so it will refuse. Paste one in the page's Keys view, or pass `--token`."
            ));
        }
    }
}

pub(crate) fn send(
    target: &str,
    hosts: &str,
    token: &str,
    dry_run: bool,
    quiet: bool,
) -> Result<Vec<Value>, String> {
    let sink: upload_rs::port::SinkFn = Arc::new(move |level: &str, text: &str| match level {
        "warn" => warn(text),
        "error" => error(text),
        _ => note(quiet, text),
    });
    upload_rs::port::send(
        target.to_string(),
        Value::String(hosts.to_string()),
        token.to_string(),
        dry_run,
        60,
        4,
        Some(sink),
    )
    .map_err(|message| plain_error(&message))
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let mut hosts = matches.get_count("hosts") > 0;
    let mut help = matches.get_count("help") > 0;
    let mut quiet = false;
    let mut json = false;
    let mut status = false;
    let mut dry_run = false;
    let mut to = String::new();
    let mut token = String::new();
    let mut timeout: i64 = 60;
    let mut parallel: i64 = 4;
    let mut files: Vec<String> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();

    let mut iter = matches
        .get_many::<OsString>("args")
        .into_iter()
        .flatten()
        .peekable();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        match text.as_str() {
            "--hosts" => hosts = true,
            "--quiet" => quiet = true,
            "--json" => json = true,
            "--status" => status = true,
            "--dry-run" => dry_run = true,
            "-h" | "--help" => help = true,
            "--to" | "--token" | "--timeout" | "--parallel" => {
                let Some(value) = iter.next() else {
                    return usage_error(
                        "upload",
                        "zaku upload",
                        &format!("argument {text}: expected one argument"),
                    );
                };
                let value = value.to_string_lossy().to_string();
                match text.as_str() {
                    "--to" => to = value,
                    "--token" => token = value,
                    "--timeout" => {
                        match parse_int_arg("upload", "zaku upload", "--timeout", &value) {
                            Ok(parsed) => timeout = parsed,
                            Err(code) => return code,
                        }
                    }
                    "--parallel" => {
                        match parse_int_arg("upload", "zaku upload", "--parallel", &value) {
                            Ok(parsed) => parallel = parsed,
                            Err(code) => return code,
                        }
                    }
                    _ => {}
                }
            }
            other if other.starts_with("--to=") => to = other["--to=".len()..].to_string(),
            other if other.starts_with("--token=") => token = other["--token=".len()..].to_string(),
            other if other.starts_with("--timeout=") || other.starts_with("--parallel=") => {
                let (flag, value) = other.split_once('=').unwrap_or(("", ""));
                let parsed = match parse_int_arg("upload", "zaku upload", flag, value) {
                    Ok(parsed) => parsed,
                    Err(code) => return code,
                };
                if flag == "--timeout" {
                    timeout = parsed;
                } else {
                    parallel = parsed;
                }
            }
            other if other.starts_with('-') => unknown.push(other.to_string()),
            _ => files.push(text),
        }
    }
    let _ = (timeout, parallel);

    if help {
        return show_help("upload");
    }
    if !unknown.is_empty() {
        return unrecognized(&unknown.join(" "));
    }

    note(quiet, "zaku 0.1.0 -- 0s");

    if !hosts && !status {
        if files.is_empty() {
            error("nothing to upload. `zaku upload <file>`, or `--hosts` to see where it can go.");
            return ExitCode::from(1);
        }
        let send_token = upload_token(&token);
        warn_upload_keys(&to, &send_token);
        let mut code = 0u8;
        let mut rows: Vec<Value> = Vec::new();
        for target in &files {
            let name = Path::new(target)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            rule(quiet, &format!("upload {name}"));
            match send(target, &to, &send_token, dry_run, quiet) {
                Err(message) => {
                    error(&message);
                    code = 2;
                    continue;
                }
                Ok(sent) => {
                    for row in &sent {
                        if json {
                            rows.push(row.clone());
                        }
                        let host = text_field(row, "host");
                        let ok = row.get("ok").and_then(Value::as_bool).unwrap_or(false);
                        if ok {
                            let url = text_field(row, "url");
                            if !url.is_empty() {
                                note(quiet, &format!("{host}: {url}"));
                            }
                            let deletion = text_field(row, "deletion");
                            if !deletion.is_empty() {
                                note(quiet, &format!("  delete with: {deletion}"));
                            }
                        } else {
                            let err = text_field(row, "error");
                            error(&format!("{host}: {err}"));
                        }
                    }
                    if sent
                        .iter()
                        .any(|row| !row.get("ok").and_then(Value::as_bool).unwrap_or(false))
                    {
                        code = 2;
                    }
                }
            }
        }
        if json {
            let document = if rows.len() == 1 {
                rows[0].clone()
            } else {
                Value::Array(rows)
            };
            let mut text = String::new();
            py_json(&document, 1, 0, &mut text);
            out_text(&text);
        }
        return if code == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(code)
        };
    }

    let rows = match upload_rs::port::available() {
        Ok(rows) => rows,
        Err(message) => {
            error(&plain_error(&message));
            return ExitCode::from(1);
        }
    };

    let mut live: Vec<(String, Value)> = Vec::new();
    if status {
        rule(quiet, "upload hosts");
        note(
            quiet,
            "asking matchaup.my whether they are up; its own page says the feed takes a while",
        );
        let seen = match upload_rs::port::liveness(None, None) {
            Ok(seen) => seen,
            Err(message) => {
                error(&plain_error(&message));
                return ExitCode::from(1);
            }
        };
        for item in seen {
            let attrs = item
                .get("attrs")
                .cloned()
                .unwrap_or_else(|| Value::Object(Default::default()));
            live.push((text_field(&attrs, "key"), attrs));
        }
        let feed_failed = live.iter().any(|(_, attrs)| {
            !attrs
                .get("feed")
                .and_then(Value::as_str)
                .unwrap_or("")
                .is_empty()
        });
        if !live.is_empty() && feed_failed {
            return ExitCode::from(2);
        }
    } else {
        rule(quiet, "upload hosts");
    }

    if json {
        let mut payload: Vec<Value> = Vec::new();
        for row in &rows {
            let mut entry = row.clone();
            if !live.is_empty() {
                let key = text_field(row, "key");
                if let Some((_, attrs)) = live.iter().find(|(k, _)| *k == key)
                    && let Some(map) = entry.as_object_mut()
                {
                    let mut state = serde_json::Map::new();
                    for field in [
                        "key",
                        "name",
                        "state",
                        "response_ms",
                        "checked",
                        "age",
                        "reason",
                        "feed",
                    ] {
                        state.insert(
                            field.to_string(),
                            attrs.get(field).cloned().unwrap_or(Value::Null),
                        );
                    }
                    map.insert("state".to_string(), Value::Object(state));
                }
            }
            payload.push(entry);
        }
        let mut text = String::new();
        py_json(&Value::Array(payload), 0, 0, &mut text);
        out_text(&text);
    }

    for row in &rows {
        let key = text_field(row, "key");
        let url = text_field(row, "url");
        let why = text_field(row, "why");
        let implemented = row
            .get("implemented")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mark = if implemented { "ok" } else { "--" };
        let seen = live.iter().find(|(k, _)| *k == key);
        let mut head = format!("{mark}  {key:<10}");
        if let Some((_, attrs)) = seen {
            let state = text_field(attrs, "state");
            head.push_str(&format!(" {state:<8}"));
        }
        note(quiet, &format!("{head} {url}"));
        if let Some((_, attrs)) = seen {
            note(quiet, &format!("    {}", liveness_text(attrs)));
        }
        if !why.is_empty() {
            note(quiet, &format!("    {why}"));
        }
    }
    ExitCode::SUCCESS
}
