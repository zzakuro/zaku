//! Glue for `zaku download`: fetch arbitrary URLs with aria2, Surge or the
//! built-in engine.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::ArgMatches;
use serde_json::Value;

use super::appinfo::{arg_error, help_for};
use super::common::{
    banner, err_line, error, expand_user, home_dir, join_path, note, out_text, py_json, rule,
};

fn url_basename(url: &str) -> String {
    let without_fragment = url.split('#').next().unwrap_or(url);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let after_scheme = match without_query.split_once("://") {
        Some((_, rest)) => rest.split_once('/').map(|(_, p)| p).unwrap_or(""),
        None => without_query,
    };
    let trimmed = after_scheme.trim_end_matches('/');
    let name = trimmed.rsplit('/').next().unwrap_or("");
    percent_decode(name)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn default_root() -> String {
    home_dir()
        .map(|home| join_path(&home, "zakuro-depots"))
        .unwrap_or_else(|| "zakuro-depots".to_string())
}

fn int_value(raw: &str, flag: &str) -> Result<i64, ExitCode> {
    raw.trim().parse::<i64>().map_err(|_| {
        arg_error(
            "download",
            &format!("argument {flag}: invalid int value: '{raw}'"),
        )
    })
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let mut quiet = false;
    let mut want_json = false;
    let mut force = false;
    let mut name = String::new();
    let mut engine = "auto".to_string();
    let mut connections: i64 = dlm_rs::port::DEFAULT_CONNECTIONS;
    let mut out = String::new();
    let mut urls: Vec<String> = Vec::new();
    let mut iter = matches
        .get_many::<OsString>("args")
        .into_iter()
        .flatten()
        .peekable();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        let mut take = |flag: &str| -> Option<String> {
            if let Some(rest) = text.strip_prefix(&format!("{flag}=")) {
                return Some(rest.to_string());
            }
            iter.next().map(|v| v.to_string_lossy().to_string())
        };
        match text.as_str() {
            "--json" => want_json = true,
            "--force" => force = true,
            "--quiet" => quiet = true,
            "--max-running" => {
                let Some(value) = take("--max-running") else {
                    return arg_error("download", "argument --max-running: expected one argument");
                };
                if int_value(&value, "--max-running").is_err() {
                    return arg_error(
                        "download",
                        &format!("argument --max-running: invalid int value: '{value}'"),
                    );
                }
            }
            "--engine" => match take("--engine") {
                Some(value) => engine = value,
                None => {
                    return arg_error("download", "argument --engine: expected one argument");
                }
            },
            "--connections" => match take("--connections") {
                Some(value) => match int_value(&value, "--connections") {
                    Ok(number) => connections = number,
                    Err(code) => return code,
                },
                None => {
                    return arg_error("download", "argument --connections: expected one argument");
                }
            },
            "--out" => match take("--out") {
                Some(value) => out = value,
                None => return arg_error("download", "argument --out: expected one argument"),
            },
            "--name" => match take("--name") {
                Some(value) => name = value,
                None => return arg_error("download", "argument --name: expected one argument"),
            },
            other if other.starts_with("--max-running=") => {
                let value = &other["--max-running=".len()..];
                if let Err(code) = int_value(value, "--max-running") {
                    return code;
                }
            }
            other if other.starts_with("--engine=") => {
                engine = other["--engine=".len()..].to_string();
            }
            other if other.starts_with("--connections=") => {
                let value = &other["--connections=".len()..];
                match int_value(value, "--connections") {
                    Ok(number) => connections = number,
                    Err(code) => return code,
                }
            }
            other if other.starts_with("--out=") => {
                out = other["--out=".len()..].to_string();
            }
            other if other.starts_with("--name=") => {
                name = other["--name=".len()..].to_string();
            }
            "-h" | "--help" => return help_for("download"),
            other if other.starts_with('-') => {
                return arg_error("download", &format!("unrecognized arguments: {other}"));
            }
            other => urls.push(other.to_string()),
        }
    }

    if !matches!(engine.as_str(), "auto" | "aria2" | "surge" | "builtin") {
        return arg_error(
            "download",
            &format!(
                "argument --engine: invalid choice: '{}' (choose from 'aria2', 'surge', 'builtin', 'auto')",
                engine
            ),
        );
    }
    if urls.is_empty() {
        return arg_error("download", "the following arguments are required: URL");
    }

    let root_raw = if out.is_empty() {
        default_root()
    } else {
        expand_user(&out)
    };
    let root = PathBuf::from(&root_raw);
    if let Some((_, library)) = crate::web::state::guard_destination(root.as_path(), "download") {
        let dest_text = super::common::norm_path(&root_raw);
        let lib_text = super::common::norm_path(&library.to_string_lossy());
        error(&format!(
            "{dest_text} is inside the Steam library at {lib_text}. This tool writes downloads, not installs, and putting one there makes Steam's view of the library and the disk disagree. Point --out somewhere else -- a plain empty directory is fine. If you know the existing library is not managed by Steam and you want the game beside it anyway, pass --allow-in-steam-library; nothing is written inside steamapps/ either way."
        ));
        return ExitCode::from(1);
    }

    let only_name = name.trim().to_string();
    let urls: Vec<String> = urls
        .into_iter()
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty())
        .collect();
    banner(quiet);
    if !only_name.is_empty() && urls.len() != 1 {
        err_line("--name names one file, so it only makes sense with one URL");
        return ExitCode::from(2);
    }

    let mut jobs: Vec<dlm_rs::port::Job> = Vec::new();
    for (index, url) in urls.iter().enumerate() {
        let base = url_basename(url);
        let fallback = format!("download-{}", index + 1);
        let name = csrin_rs::port::safe_name(
            if only_name.is_empty() {
                base.clone()
            } else {
                only_name.clone()
            },
            fallback,
        )
        .unwrap_or_default();
        let dest = Path::new(&root_raw).join(&name);
        jobs.push(dlm_rs::port::Job {
            url: url.clone(),
            dest,
            referer: String::new(),
            cookie: String::new(),
            name,
            skip_existing: true,
        });
    }
    if jobs.is_empty() {
        err_line("nothing to download");
        return ExitCode::from(2);
    }

    let chosen = dlm_rs::port::choose(&engine, None);
    rule(
        quiet,
        &format!(
            "{} file(s) into {} (engine: {chosen})",
            jobs.len(),
            root_raw
        ),
    );

    let mut emit = |line: &str| note(quiet, line);
    let results = dlm_rs::port::run_downloads(
        &jobs,
        &engine,
        if connections == 0 { 1 } else { connections },
        Some(&mut emit),
        None,
        force,
    );

    let dicts: Vec<Value> = results.iter().map(|r| r.to_dict()).collect();
    if want_json {
        let mut text = String::new();
        py_json(&Value::Array(dicts.clone()), 1, 0, &mut text);
        out_text(&text);
    } else {
        for item in &results {
            let status = if item.skipped {
                "skipped, already there".to_string()
            } else {
                format!("{} {} bytes", item.engine, item.size)
            };
            let suffix = if item.ok {
                String::new()
            } else {
                format!("  !! {}", item.reason)
            };
            note(quiet, &format!("  {}: {status}{suffix}", item.name));
        }
        let summary = dlm_rs::port::summarise(Value::Array(dicts)).unwrap_or_default();
        note(quiet, &summary);
    }
    if results.iter().all(|r| r.ok) {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}
