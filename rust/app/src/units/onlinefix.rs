//! Glue for `zaku onlinefix`: install a prebuilt online fix from online-fix.me.
//!
//! Argument validation and the missing-game refusal answer natively; the live
//! search and install run through `onlinefix-rs`.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use clap::ArgMatches;
use serde_json::Value;

use super::common::{banner, err_line, error, note, out_text, py_json, rule};
use super::fix::{show_help, unrecognized, usage_error};

fn print_json(value: &Value, indent: usize) {
    let mut text = String::new();
    py_json(value, indent, 0, &mut text);
    out_text(&text);
}

fn ratio_text(ratio: f64) -> String {
    let pct = format!("{:.0}%", ratio * 100.0);
    format!("{pct:>5}")
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let mut quiet = false;
    let mut want_json = false;
    let mut dry_run = false;
    let mut help = matches.get_count("help") > 0;
    let mut search: Option<String> = None;
    let mut game: Option<String> = None;
    let mut name = String::new();
    let mut keep = String::new();
    let mut unknown: Vec<String> = Vec::new();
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
            "--dry-run" => dry_run = true,
            "--quiet" => quiet = true,
            "--name" | "--keep" => {
                let Some(value) = take(text.as_str()) else {
                    return usage_error(
                        "onlinefix",
                        "zaku onlinefix",
                        &format!("argument {text}: expected one argument"),
                    );
                };
                if text == "--name" {
                    name = value;
                } else {
                    keep = value;
                }
            }
            "--search" => match take("--search") {
                Some(value) => search = Some(value),
                None => {
                    return usage_error(
                        "onlinefix",
                        "zaku onlinefix",
                        "argument --search: expected one argument",
                    );
                }
            },
            other if other.starts_with("--name=") => {
                name = other["--name=".len()..].to_string();
            }
            other if other.starts_with("--keep=") => {
                keep = other["--keep=".len()..].to_string();
            }
            other if other.starts_with("--search=") => {
                search = Some(other["--search=".len()..].to_string());
            }
            other if other.starts_with("--max-running") => {}
            "-h" | "--help" => help = true,
            other if other.starts_with('-') => unknown.push(other.to_string()),
            other => {
                if game.is_some() {
                    unknown.push(other.to_string());
                } else {
                    game = Some(other.to_string());
                }
            }
        }
    }

    if help {
        return show_help("onlinefix");
    }
    if !unknown.is_empty() {
        return unrecognized(&unknown.join(" "));
    }

    let query = search.as_deref().map(str::trim).unwrap_or("").to_string();
    let game_text = game.clone().unwrap_or_default();
    banner(quiet);
    if !query.is_empty() {
        rule(quiet, "searching online-fix.me");
        let hits = match onlinefix_rs::port::search(&query) {
            Ok(hits) => hits,
            Err(message) => {
                error(&format!("Refused: {message}"));
                return ExitCode::from(1);
            }
        };
        let mut sorted = hits;
        sorted.sort_by(|left, right| {
            right
                .ratio
                .partial_cmp(&left.ratio)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if want_json {
            let rows: Vec<Value> = sorted.iter().map(|hit| hit.to_dict()).collect();
            print_json(&Value::Array(rows), 2);
        } else {
            for hit in sorted.iter().take(10) {
                note(
                    quiet,
                    &format!("{}  {}  {}", ratio_text(hit.ratio), hit.title, hit.url),
                );
            }
        }
        return ExitCode::SUCCESS;
    }
    if game_text.is_empty() {
        error("onlinefix needs a game directory, or --search TEXT");
        return ExitCode::from(1);
    }
    rule(quiet, "searching online-fix.me");
    let mut emit = |line: &str| note(quiet, line);
    let result = match onlinefix_rs::port::install(
        Path::new(&game_text),
        &name,
        dry_run,
        &keep,
        &mut emit,
    ) {
        Ok(result) => result,
        Err(message) => {
            error(&message);
            return ExitCode::from(1);
        }
    };
    if want_json {
        print_json(&result.to_dict(), 2);
    } else if result.ok {
        let verb = if dry_run { "would write" } else { "wrote" };
        rule(
            quiet,
            &format!("{}: {verb} {} file(s)", result.title, result.written.len()),
        );
        if !result.removed.is_empty() {
            let shown: Vec<&str> = result.removed.iter().take(6).map(String::as_str).collect();
            note(
                quiet,
                &format!("removed the STAR emulator: {}", shown.join(", ")),
            );
        }
        if !result.marker.is_empty() {
            note(quiet, &format!("marker: {}", result.marker));
        }
    } else {
        err_line(&result.reason);
    }
    if result.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}
