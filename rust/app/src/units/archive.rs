//! Glue for `zaku archive`: packs a patched game folder with 7-Zip or WinRAR,
//! lists the archivers (`--tools`), or says what a dry run would do.
//!
//! `--quiet` is answered natively (the crate logs its progress to stderr with no
//! quiet switch, so the quiet pack path mirrors its checks without the notes).
//! `--upload` still falls back because `upload-rs` does not port the sender yet.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use clap::ArgMatches;
use serde_json::{Map, Value, json};

use super::common::{banner, error, expand_user, note, out_text, py_json, rule};
use super::fix::{show_help, unrecognized, usage_error};

const CANDIDATES_7Z: [&str; 2] = [
    r"C:\Program Files\7-Zip\7z.exe",
    r"C:\Program Files (x86)\7-Zip\7z.exe",
];
const CANDIDATES_RAR: [&str; 2] = [
    r"C:\Program Files\WinRAR\Rar.exe",
    r"C:\Program Files (x86)\WinRAR\Rar.exe",
];
const EXCLUDE_DIRS: [&str; 1] = ["DepotDownloader"];

fn marker_attrs<'a>(item: &'a Value, class: &str) -> Option<&'a Map<String, Value>> {
    let map = item.as_object()?;
    if map.get("$object").and_then(Value::as_str) != Some(class) {
        return None;
    }
    map.get("attrs")?.as_object()
}

fn commas(value: i64) -> String {
    let digits = value.abs().to_string();
    let mut out = String::new();
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if value < 0 { format!("-{out}") } else { out }
}

fn same_path(a: &Path, b: &Path) -> bool {
    let ca = fs::canonicalize(a);
    let cb = fs::canonicalize(b);
    match (ca, cb) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

fn merge_tree(source: &Path, dest: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = dest.join(entry.file_name());
        if fs::metadata(&from)?.is_dir() {
            merge_tree(&from, &to)?;
        } else {
            if let Some(parent) = to.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn stage_extras_quiet(
    game: &Path,
    extras: &[String],
    dry_run: bool,
) -> Result<Vec<String>, String> {
    if extras.len() > 5 {
        return Err(format!(
            "archive.ExtrasError: {} extras given; a pack carries at most 5. Put the rest in a folder and add that.",
            extras.len()
        ));
    }
    let mut placed: Vec<String> = Vec::new();
    for raw in extras {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cleaned = trimmed.trim_matches('"');
        let source = PathBuf::from(expand_user(cleaned));
        if fs::metadata(&source).is_err() {
            return Err(format!(
                "archive.ExtrasError: extra not found: {}",
                source.to_string_lossy().replace('/', "\\")
            ));
        }
        let name = source
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let dest = if name.is_empty() {
            game.to_path_buf()
        } else {
            game.join(&name)
        };
        if same_path(&source, game) || same_path(&dest, &source) {
            placed.push(name);
            continue;
        }
        if dry_run {
            placed.push(name);
            continue;
        }
        let outcome: std::io::Result<()> = (|| {
            if fs::metadata(&source)?.is_dir() {
                merge_tree(&source, &dest)?;
            } else if dest.is_file() && fs::read(&dest)? == fs::read(&source)? {
            } else {
                if let Some(parent) = dest.parent()
                    && !parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(parent)?;
                }
                let target = if dest.is_dir() {
                    dest.join(&name)
                } else {
                    dest.clone()
                };
                fs::copy(&source, &target)?;
            }
            Ok(())
        })();
        if let Err(err) = outcome {
            return Err(format!("archive.ExtrasError: could not add {name}: {err}"));
        }
        placed.push(name);
    }
    Ok(placed)
}

fn walk_sizes(game: &Path) -> (u64, u64) {
    fn rec(dir: &Path, files: &mut u64, size: &mut u64) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let meta = fs::metadata(&path);
            if meta.as_ref().map(|m| m.is_dir()).unwrap_or(false) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if EXCLUDE_DIRS.contains(&name.as_str()) {
                    continue;
                }
                let symlink = entry.file_type().map(|t| t.is_symlink()).unwrap_or(false);
                if !symlink {
                    rec(&path, files, size);
                }
            } else {
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                *size += meta.len();
                *files += 1;
            }
        }
    }
    let mut files = 0_u64;
    let mut size = 0_u64;
    rec(game, &mut files, &mut size);
    (files, size)
}

fn find_tool(want: &str) -> Result<(String, PathBuf), String> {
    let wanted = want.trim().to_ascii_lowercase();
    let check = |paths: &[&str]| -> Option<PathBuf> {
        paths.iter().map(PathBuf::from).find(|p| p.is_file())
    };
    if !wanted.is_empty() {
        let paths: &[&str] = if wanted == "7z" {
            &CANDIDATES_7Z
        } else if wanted == "rar" {
            &CANDIDATES_RAR
        } else {
            return Err(format!(
                "archive.ArchiverMissing: unknown format '{wanted}'; this packs with 7z or rar"
            ));
        };
        if let Some(found) = check(paths) {
            return Ok((wanted, found));
        }
        return Err(format!(
            "archive.ArchiverMissing: {wanted} is not installed. Looked in: {}",
            paths.join(", ")
        ));
    }
    if let Some(found) = check(&CANDIDATES_7Z) {
        return Ok(("7z".to_string(), found));
    }
    if let Some(found) = check(&CANDIDATES_RAR) {
        return Ok(("rar".to_string(), found));
    }
    Err(format!(
        "archive.ArchiverMissing: no archiver is installed, so nothing can be packed. Install 7-Zip (looked in {}) or WinRAR (looked in {}), or pass --format.",
        CANDIDATES_7Z.join(", "),
        CANDIDATES_RAR.join(", ")
    ))
}

fn output_name(game: &Path, tool: &str, tag: &str) -> PathBuf {
    let label = if tag.is_empty() { "[ZAKURO]" } else { tag };
    let name = game
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let file = format!("{name} {label}.{tool}");
    match game.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(file),
        _ => PathBuf::from(file),
    }
}

fn run_quiet_build(
    target: &str,
    zip: &str,
    format: &str,
    dry_run: bool,
    tag: &str,
    extras: &[String],
) -> Result<Value, String> {
    let game = PathBuf::from(expand_user(target.trim()));
    if fs::metadata(&game).map(|m| !m.is_dir()).unwrap_or(true) {
        return Err(format!(
            "FileNotFoundError: {} is not a folder",
            game.to_string_lossy()
        ));
    }
    if !game.join(".zaku-fix.json").is_file() {
        let shown = game.to_string_lossy().replace('/', "\\");
        return Err(format!(
            "SystemExit: {shown} has no patch in it -- no .zaku-fix.json, so nothing was changed here and an archive would be a copy of the game rather than a crack. Run `zaku fix {shown}` first, or point this at a folder that has been patched."
        ));
    }
    let added = stage_extras_quiet(&game, extras, dry_run)?;
    let mut notes: Vec<String> = Vec::new();
    if !added.is_empty() {
        notes.push(format!(
            "{} extra(s) carried in: {}",
            added.len(),
            added.join(", ")
        ));
    }
    let (name, exe) = find_tool(format)?;
    let dest = if !zip.is_empty() {
        PathBuf::from(expand_user(zip))
    } else {
        output_name(&game, &name, tag)
    };
    let (files, size) = walk_sizes(&game);
    if files == 0 {
        return Err(format!(
            "SystemExit: {} has no files in it",
            game.to_string_lossy()
        ));
    }
    if dest.exists() && !dry_run {
        return Err(format!(
            "SystemExit: {} already exists. Move it or point --out somewhere else; this will not overwrite an archive.",
            dest.to_string_lossy()
        ));
    }
    if dry_run {
        return Ok(json!({
            "archive": dest.to_string_lossy().replace('/', "\\"),
            "tool": name,
            "files": files,
            "bytes_in": size,
            "notes": notes
        }));
    }
    let dest_text = dest.to_string_lossy().to_string();
    let mut command = if name == "rar" {
        // SPAWNS: packs with WinRAR, as the original does
        let mut c = super::common::no_window(Command::new(&exe));
        c.arg("a")
            .arg("-r")
            .arg("-y")
            .arg("-m3")
            .arg(&dest_text)
            .arg(".\\");
        c
    } else {
        // SPAWNS: packs with 7-Zip, as the original does
        let mut c = super::common::no_window(Command::new(&exe));
        c.arg("a").arg("-mx=5").arg("-y").arg(&dest_text).arg(".");
        c
    };
    let output = command
        .current_dir(&game)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("FileNotFoundError: {e}"))?;
    if !output.status.success() {
        let code = output.status.code().unwrap_or(-1);
        let raw = if !output.stderr.is_empty() {
            &output.stderr
        } else {
            &output.stdout
        };
        let text = String::from_utf8_lossy(raw).to_string();
        let trimmed = text.trim();
        let tail = trimmed.lines().last().unwrap_or("no message");
        return Err(format!("SystemExit: {name} exited {code}: {tail}"));
    }
    Ok(json!({
        "archive": dest_text.replace('/', "\\"),
        "tool": name,
        "files": files,
        "bytes_in": size,
        "notes": notes
    }))
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let mut want_json = false;
    let mut quiet = false;
    let mut tools_list = false;
    let mut dry_run = false;
    let mut zip = String::new();
    let mut format = String::new();
    let mut tag = String::new();
    let mut extras: Vec<String> = Vec::new();
    let mut games: Vec<String> = Vec::new();
    let mut upload = String::new();
    let mut upload_token_arg = String::new();
    let mut help = matches.get_count("help") > 0;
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
        if text == "--json" {
            want_json = true;
        } else if text == "--quiet" {
            quiet = true;
        } else if text == "--tools" {
            tools_list = true;
        } else if text == "--dry-run" {
            dry_run = true;
        } else if text == "-h" || text == "--help" {
            help = true;
        } else if text == "--zip" || text.starts_with("--zip=") {
            match take("--zip") {
                Some(value) => zip = value,
                None => {
                    return usage_error(
                        "archive",
                        "zaku archive",
                        "argument --zip: expected one argument",
                    );
                }
            }
        } else if text == "--format" || text.starts_with("--format=") {
            match take("--format") {
                Some(value) => format = value,
                None => {
                    return usage_error(
                        "archive",
                        "zaku archive",
                        "argument --format: expected one argument",
                    );
                }
            }
        } else if text == "--tag" || text.starts_with("--tag=") {
            match take("--tag") {
                Some(value) => tag = value,
                None => {
                    return usage_error(
                        "archive",
                        "zaku archive",
                        "argument --tag: expected one argument",
                    );
                }
            }
        } else if text == "--add" || text.starts_with("--add=") {
            match take("--add") {
                Some(value) => extras.push(value),
                None => {
                    return usage_error(
                        "archive",
                        "zaku archive",
                        "argument --add: expected one argument",
                    );
                }
            }
        } else if text == "--upload" || text.starts_with("--upload=") {
            match take("--upload") {
                Some(value) => upload = value,
                None => {
                    return usage_error(
                        "archive",
                        "zaku archive",
                        "argument --upload: expected one argument",
                    );
                }
            }
        } else if text == "--upload-token" || text.starts_with("--upload-token=") {
            match take("--upload-token") {
                Some(value) => upload_token_arg = value,
                None => {
                    return usage_error(
                        "archive",
                        "zaku archive",
                        "argument --upload-token: expected one argument",
                    );
                }
            }
        } else if text == "--max-running" || text.starts_with("--max-running=") {
            match take("--max-running") {
                Some(value) => {
                    if value.trim().parse::<i64>().is_err() {
                        return usage_error(
                            "archive",
                            "zaku archive",
                            &format!("argument --max-running: invalid int value: '{value}'"),
                        );
                    }
                }
                None => {
                    return usage_error(
                        "archive",
                        "zaku archive",
                        "argument --max-running: expected one argument",
                    );
                }
            }
        } else if text.starts_with('-') {
            unknown.push(text);
        } else {
            games.push(text);
        }
    }

    if help {
        return show_help("archive");
    }
    if !unknown.is_empty() {
        return unrecognized(&unknown.join(" "));
    }
    if !matches!(format.as_str(), "" | "7z" | "rar") {
        return usage_error(
            "archive",
            "zaku archive",
            &format!(
                "argument --format: invalid choice: '{}' (choose from , 7z, rar)",
                format
            ),
        );
    }
    let games: Vec<String> = games.into_iter().filter(|g| !g.is_empty()).collect();

    banner(quiet);

    if tools_list {
        let rows = match archive_rs::port::available() {
            Ok(rows) => rows,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        rule(quiet, "archivers");
        for row in &rows {
            let tool = row.get("tool").and_then(Value::as_str).unwrap_or_default();
            let path = row.get("path").and_then(Value::as_str).unwrap_or_default();
            let installed = row
                .get("installed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mark = if installed { "ok" } else { "--" };
            let where_text = if !path.is_empty() {
                path.to_string()
            } else {
                match tool {
                    "7z" => CANDIDATES_7Z.join(", "),
                    _ => CANDIDATES_RAR.join(", "),
                }
            };
            note(quiet, &format!("{mark}  {tool:<4} {where_text}"));
        }
        return ExitCode::SUCCESS;
    }

    if games.is_empty() {
        error(
            "nothing to pack. `zaku archive \"<game dir>\"`, or `--tools` to see which archivers are installed.",
        );
        return ExitCode::from(1);
    }

    let mut code = 0u8;
    for target in &games {
        let made = if quiet {
            run_quiet_build(target, &zip, &format, dry_run, &tag, &extras)
        } else {
            let extras_value = if extras.is_empty() {
                None
            } else {
                Some(Value::Array(
                    extras.iter().cloned().map(Value::String).collect(),
                ))
            };
            archive_rs::port::build(
                Value::String(target.clone()),
                Value::String(zip.clone()),
                format.clone(),
                dry_run,
                tag.clone(),
                extras_value,
            )
            .map(|v| {
                marker_attrs(&v, "Archive")
                    .map(|attrs| Value::Object(attrs.clone()))
                    .unwrap_or(v)
            })
        };
        let made = match made {
            Ok(value) => value,
            Err(message) => {
                if let Some(rest) = message.strip_prefix("SystemExit: ") {
                    error(rest);
                    return ExitCode::from(1);
                }
                let text = message
                    .strip_prefix("archive.ArchiverMissing: ")
                    .or_else(|| message.strip_prefix("archive.ExtrasError: "))
                    .or_else(|| message.strip_prefix("FileNotFoundError: "))
                    .unwrap_or(&message);
                error(text);
                code = 2;
                continue;
            }
        };
        let archive = made
            .get("archive")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let tool = made
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let files = made.get("files").and_then(Value::as_i64).unwrap_or(0);
        let bytes_in = made.get("bytes_in").and_then(Value::as_i64).unwrap_or(0);
        let notes = made.get("notes").cloned().unwrap_or_else(|| json!([]));

        if want_json {
            let mut doc = Map::new();
            doc.insert("archive".to_string(), Value::String(archive.clone()));
            doc.insert("tool".to_string(), Value::String(tool));
            doc.insert("files".to_string(), json!(files));
            doc.insert("bytes_in".to_string(), json!(bytes_in));
            doc.insert("notes".to_string(), notes);
            let mut text = String::new();
            py_json(&Value::Object(doc), 1, 0, &mut text);
            out_text(&text);
        } else {
            note(
                quiet,
                &format!(
                    "{archive} - {files} files, {} bytes in, packed by {tool}",
                    commas(bytes_in)
                ),
            );
        }
        if !upload.is_empty() && !dry_run && !archive.is_empty() {
            let send_token = super::upload::upload_token(&upload_token_arg);
            super::upload::warn_upload_keys(&upload, &send_token);
            match super::upload::send(&archive, &upload, &send_token, false, quiet) {
                Err(message) => {
                    error(&format!("packed, but not uploaded: {message}"));
                    code = 2;
                }
                Ok(sent) => {
                    for row in &sent {
                        let host = row.get("host").and_then(Value::as_str).unwrap_or_default();
                        let ok = row.get("ok").and_then(Value::as_bool).unwrap_or(false);
                        if ok {
                            let url = row.get("url").and_then(Value::as_str).unwrap_or_default();
                            note(quiet, &format!("{host}: {url}"));
                        } else {
                            let err = row.get("error").and_then(Value::as_str).unwrap_or_default();
                            error(&format!("{host}: {err}"));
                            code = 2;
                        }
                    }
                }
            }
        }
    }

    if code == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(code)
    }
}
