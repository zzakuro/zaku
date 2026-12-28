//! Glue for `zaku csrin`: browse cs.rin.ru threads and queue their files.
//!
//! Argument validation and usage refusals match the original parser. The live
//! board actions answer natively through `csrin-rs`; downloads go through
//! `dlm-rs` so the engine and connection flags behave as in `zaku download`.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use clap::ArgMatches;
use serde_json::{Map, Value};

use super::common::{
    banner, err_line, home_dir, join_path, note, out_text, py_json, py_repr, rule,
};
use super::fix::{parse_int_arg, show_help, unrecognized, usage_error};

const ENGINES: [&str; 4] = ["aria2", "surge", "builtin", "auto"];

fn default_root() -> String {
    home_dir()
        .map(|home| join_path(&home, "zakuro-depots"))
        .unwrap_or_else(|| "zakuro-depots".to_string())
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `Path(urllib.parse.urlsplit(url).path).name`.
fn url_path_name(url: &str) -> String {
    let after = url.split_once("://").map_or(url, |(_, rest)| rest);
    let without_fragment = after.split('#').next().unwrap_or(after);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let path = match without_query.split_once('/') {
        Some((_, rest)) => rest,
        None => "",
    };
    if path.is_empty() {
        return String::new();
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed.rsplit('/').next().unwrap_or("").to_string()
}

fn split_stem_suffix(name: &str) -> (String, String) {
    let Some(index) = name.rfind('.') else {
        return (name.to_string(), String::new());
    };
    if index == 0 || index + 1 == name.len() {
        return (name.to_string(), String::new());
    }
    (name[..index].to_string(), name[index..].to_string())
}

fn unique_name(name: String, seed: &str, taken: &mut Vec<String>) -> String {
    if !taken.contains(&name) {
        taken.push(name.clone());
        return name;
    }
    let (stem, suffix) = split_stem_suffix(&name);
    unique_name(format!("{stem}-{seed}{suffix}"), seed, taken)
}

fn print_json(value: &Value, indent: usize) {
    let mut text = String::new();
    py_json(value, indent, 0, &mut text);
    out_text(&text);
}

fn csrin_get(
    target: &str,
    want_json: bool,
    quiet: bool,
    links: bool,
    engine: &str,
    connections: i64,
    force: bool,
) -> Result<ExitCode, String> {
    if target.is_empty() {
        err_line("a topic id goes after `get`: zaku csrin get 123456 --out DIR");
        return Ok(ExitCode::from(2));
    }
    let transport = csrin_rs::port::opener();
    let found = csrin_rs::port::thread_with(&transport, target, 0, "", true)?;
    let out = default_root();
    let cookie = csrin_rs::port::cookie();
    let mut jobs: Vec<dlm_rs::port::Job> = Vec::new();
    let mut taken: Vec<String> = Vec::new();

    for item in &found.downloads {
        let fallback = format!("attachment-{}", item.attachment_id);
        let safe = csrin_rs::port::safe_name(item.name.clone(), fallback)?;
        let name = unique_name(safe, &item.attachment_id, &mut taken);
        let dest = Path::new(&out).join(&name);
        jobs.push(dlm_rs::port::Job {
            url: item.url.clone(),
            dest,
            referer: found.url.clone(),
            cookie: cookie.clone(),
            name,
            skip_existing: true,
        });
    }
    if links {
        for (index, mirror) in found.links.iter().enumerate() {
            let seed = (index + 1).to_string();
            let base = url_path_name(&mirror.url);
            let decoded = percent_decode(&base);
            let fallback = format!("link-{}", index + 1);
            let safe = csrin_rs::port::safe_name(decoded, fallback)?;
            let name = unique_name(safe, &seed, &mut taken);
            let dest = Path::new(&out).join(&name);
            jobs.push(dlm_rs::port::Job {
                url: mirror.url.clone(),
                dest,
                referer: found.url.clone(),
                cookie: cookie.clone(),
                name,
                skip_existing: true,
            });
        }
    }

    if jobs.is_empty() {
        let said = if links {
            "no attachments"
        } else {
            "no attachments (and --links was not given)"
        };
        err_line(&format!(
            "{}: {said}, so there is nothing to fetch",
            found.title
        ));
        return Ok(ExitCode::from(3));
    }

    rule(
        quiet,
        &format!("{}: {} file(s) into {out}", found.title, jobs.len()),
    );
    let mut emit = |line: &str| note(quiet, line);
    let results = dlm_rs::port::run_downloads(
        &jobs,
        engine,
        if connections == 0 { 1 } else { connections },
        Some(&mut emit),
        None,
        force,
    );

    let dicts: Vec<Value> = results.iter().map(|item| item.to_dict()).collect();
    if want_json {
        let mut doc = Map::new();
        doc.insert("thread".to_string(), found.to_dict());
        doc.insert("results".to_string(), Value::Array(dicts.clone()));
        print_json(&Value::Object(doc), 1);
    } else {
        for item in &results {
            let where_text = if item.skipped {
                "skipped".to_string()
            } else {
                let engine_text = if item.engine.is_empty() {
                    "engine"
                } else {
                    item.engine.as_str()
                };
                format!("{engine_text} {} bytes", item.size)
            };
            let suffix = if item.ok {
                String::new()
            } else {
                format!("  !! {}", item.reason)
            };
            note(quiet, &format!("  {}: {where_text}{suffix}", item.name));
        }
        let summary = dlm_rs::port::summarise(Value::Array(dicts)).unwrap_or_default();
        note(quiet, &summary);
    }
    if results.iter().all(|item| item.ok) {
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::from(2))
    }
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let mut quiet = false;
    let mut want_json = false;
    let mut links = false;
    let mut force = false;
    let mut help = matches.get_count("help") > 0;
    let mut action: Option<String> = None;
    let mut target: Option<String> = None;
    let mut forum_id = String::new();
    let mut engine = "auto".to_string();
    let mut connections: i64 = dlm_rs::port::DEFAULT_CONNECTIONS;
    let mut limit: i64 = 20;
    let mut unknown: Vec<String> = Vec::new();
    let mut iter = matches
        .get_many::<OsString>("args")
        .into_iter()
        .flatten()
        .peekable();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        let mut take = |name: &str| -> Option<String> {
            if let Some(rest) = text.strip_prefix(&format!("{name}=")) {
                return Some(rest.to_string());
            }
            iter.next().map(|v| v.to_string_lossy().to_string())
        };
        match text.as_str() {
            "--json" => want_json = true,
            "--links" => links = true,
            "--force" => force = true,
            "--quiet" => quiet = true,
            "--max-running" | "--forum" | "--engine" | "--connections" | "--limit" => {
                let Some(value) = take(text.as_str()) else {
                    return usage_error(
                        "csrin",
                        "zaku csrin",
                        &format!("argument {text}: expected one argument"),
                    );
                };
                match text.as_str() {
                    "--max-running" => {
                        if let Err(code) =
                            parse_int_arg("csrin", "zaku csrin", "--max-running", &value)
                        {
                            return code;
                        }
                    }
                    "--forum" => forum_id = value,
                    "--engine" => {
                        if !ENGINES.contains(&value.as_str()) {
                            return usage_error(
                                "csrin",
                                "zaku csrin",
                                &format!(
                                    "argument --engine: invalid choice: '{value}' (choose from 'aria2', 'surge', 'builtin', 'auto')"
                                ),
                            );
                        }
                        engine = value;
                    }
                    "--connections" => {
                        match parse_int_arg("csrin", "zaku csrin", "--connections", &value) {
                            Ok(number) => connections = number,
                            Err(code) => return code,
                        }
                    }
                    "--limit" => match parse_int_arg("csrin", "zaku csrin", "--limit", &value) {
                        Ok(number) => limit = number,
                        Err(code) => return code,
                    },
                    _ => {}
                }
            }
            other
                if other.starts_with("--max-running=")
                    || other.starts_with("--forum=")
                    || other.starts_with("--engine=")
                    || other.starts_with("--connections=")
                    || other.starts_with("--limit=") =>
            {
                let (flag, value) = other.split_once('=').unwrap_or(("", ""));
                match flag {
                    "--max-running" => {
                        if let Err(code) =
                            parse_int_arg("csrin", "zaku csrin", "--max-running", value)
                        {
                            return code;
                        }
                    }
                    "--forum" => forum_id = value.to_string(),
                    "--engine" => {
                        if !ENGINES.contains(&value) {
                            return usage_error(
                                "csrin",
                                "zaku csrin",
                                &format!(
                                    "argument --engine: invalid choice: '{value}' (choose from 'aria2', 'surge', 'builtin', 'auto')"
                                ),
                            );
                        }
                        engine = value.to_string();
                    }
                    "--connections" => {
                        match parse_int_arg("csrin", "zaku csrin", "--connections", value) {
                            Ok(number) => connections = number,
                            Err(code) => return code,
                        }
                    }
                    "--limit" => match parse_int_arg("csrin", "zaku csrin", "--limit", value) {
                        Ok(number) => limit = number,
                        Err(code) => return code,
                    },
                    _ => {}
                }
            }
            "-h" | "--help" => help = true,
            other if other.starts_with('-') => unknown.push(other.to_string()),
            other => {
                if action.is_none() {
                    if !matches!(other, "search" | "latest" | "topic" | "get") {
                        return usage_error(
                            "csrin",
                            "zaku csrin",
                            &format!(
                                "argument action: invalid choice: '{other}' (choose from 'search', 'latest', 'topic', 'get')"
                            ),
                        );
                    }
                    action = Some(other.to_string());
                } else if target.is_none() {
                    target = Some(other.to_string());
                } else {
                    unknown.push(other.to_string());
                }
            }
        }
    }

    if help {
        return show_help("csrin");
    }
    if !unknown.is_empty() {
        return unrecognized(&unknown.join(" "));
    }
    let action = action.unwrap_or_else(|| "search".to_string());
    let target = target.unwrap_or_default();
    let trimmed = target.trim().to_string();
    let limit = if limit == 0 { 20 } else { limit.max(1) };
    banner(quiet);

    let outcome: Result<ExitCode, String> = match action.as_str() {
        "latest" => {
            let transport = csrin_rs::port::opener();
            let forum = if !forum_id.is_empty() {
                forum_id.clone()
            } else {
                trimmed.clone()
            };
            csrin_rs::port::forum_with(&transport, &forum, 0, "").map(|topics| {
                let shown: Vec<&csrin_rs::port::Topic> =
                    topics.iter().take(limit as usize).collect();
                if want_json {
                    let value = Value::Array(
                        shown.iter().map(|topic| topic.to_dict()).collect(),
                    );
                    print_json(&value, 1);
                } else {
                    for topic in &shown {
                        note(
                            quiet,
                            &format!(
                                "{:>8}  {:>5}  {}",
                                topic.topic_id, topic.replies, topic.title
                            ),
                        );
                    }
                    if forum_id.is_empty() && trimmed.is_empty() {
                        note(
                            quiet,
                            "that is the board index; `--forum 22` lists Steam Content Sharing, `--forum 20` the Developer Forum",
                        );
                    }
                }
                if topics.is_empty() {
                    ExitCode::from(3)
                } else {
                    ExitCode::SUCCESS
                }
            })
        }
        "search" => {
            if trimmed.is_empty() {
                err_line(
                    "a search term goes after the action: 'zaku csrin search \"hollow knight\"'",
                );
                Ok(ExitCode::from(2))
            } else {
                rule(
                    quiet,
                    &format!("searching cs.rin.ru for {}", py_repr(&trimmed)),
                );
                let transport = csrin_rs::port::opener();
                csrin_rs::port::search_with(&transport, &trimmed, &forum_id, 0, "").map(
                    |found| {
                        let shown: Vec<&csrin_rs::port::Topic> =
                            found.topics.iter().take(limit as usize).collect();
                        if want_json {
                            let mut doc = Map::new();
                            doc.insert("term".into(), Value::String(found.term.clone()));
                            doc.insert("url".into(), Value::String(found.url.clone()));
                            doc.insert(
                                "topics".into(),
                                Value::Array(shown.iter().map(|t| t.to_dict()).collect()),
                            );
                            print_json(&Value::Object(doc), 1);
                        } else {
                            for topic in &shown {
                                note(
                                    quiet,
                                    &format!(
                                        "{:>8}  {:>5}  {}",
                                        topic.topic_id, topic.replies, topic.title
                                    ),
                                );
                            }
                            if shown.is_empty() {
                                note(
                                    quiet,
                                    "no threads matched. The board is searched by title, so the game's name alone is the better query",
                                );
                            }
                        }
                        if found.topics.is_empty() {
                            ExitCode::from(3)
                        } else {
                            ExitCode::SUCCESS
                        }
                    },
                )
            }
        }
        "topic" => {
            if trimmed.is_empty() {
                err_line("a topic id goes after `topic`: zaku csrin topic 123456");
                Ok(ExitCode::from(2))
            } else {
                let transport = csrin_rs::port::opener();
                csrin_rs::port::thread_with(&transport, &trimmed, 0, "", true).map(|found| {
                    if want_json {
                        print_json(&found.to_dict(), 1);
                    } else {
                        note(quiet, &found.title);
                        note(
                            quiet,
                            &format!("  {}  ({} page(s))", found.url, found.pages),
                        );
                        for item in &found.downloads {
                            note(
                                quiet,
                                &format!("  attachment {:>10}  {}", item.attachment_id, item.name),
                            );
                        }
                        for mirror in &found.links {
                            note(quiet, &format!("  {:<28}  {}", mirror.host, mirror.url));
                        }
                        if found.downloads.is_empty() && found.links.is_empty() {
                            note(quiet, "  nothing on the first page points at a file");
                        }
                    }
                    ExitCode::SUCCESS
                })
            }
        }
        "get" => csrin_get(
            &trimmed,
            want_json,
            quiet,
            links,
            &engine,
            connections,
            force,
        ),
        _ => Ok(ExitCode::from(2)),
    };

    match outcome {
        Ok(code) => code,
        Err(message) => {
            err_line(&message);
            ExitCode::from(2)
        }
    }
}
