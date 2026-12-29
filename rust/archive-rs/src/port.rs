//! The Rust port of `archive.py`.
//!
//! Packs a patched game folder with 7-Zip or WinRAR, or reports what a dry run
//! would do. Recordings use the fixture tree and never start either archiver.

#![forbid(unsafe_code)]

#[rustfmt::skip]
mod inner {

use serde_json::{json, Map, Value};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command as Program, Stdio}; // SPAWNS: 7z.exe or Rar.exe, as the original does
use std::thread;
use std::time::{Duration, Instant};

const TAG: &str = "[ZAKURO]";
const MAX_EXTRAS: usize = 5;
const SEVEN_LEVEL: u32 = 5;
const RAR_LEVEL: &str = "-m3";
const EXCLUDE_DIRS: [&str; 1] = ["DepotDownloader"];
const SEVEN_PATHS: [&str; 2] = [r"C:\Program Files\7-Zip\7z.exe", r"C:\Program Files (x86)\7-Zip\7z.exe"];
const RAR_PATHS: [&str; 2] = [r"C:\Program Files\WinRAR\Rar.exe", r"C:\Program Files (x86)\WinRAR\Rar.exe"];

fn exists(path: &Path) -> bool { fs::metadata(path).is_ok() }
fn is_file(path: &Path) -> bool { fs::metadata(path).map(|m| m.is_file()).unwrap_or(false) }
fn is_dir(path: &Path) -> bool { fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false) }

fn py_path_str(text: &str) -> String {
    if text.is_empty() { return ".".to_string(); }
    let t = text.replace('/', "\\");
    let (prefix, rest): (String, String) = if let Some(after) = t.strip_prefix("\\\\?\\") {
        (String::new(), after.to_string())
    } else if let Some(after) = t.strip_prefix("\\\\") {
        let mut it = after.splitn(3, '\\');
        let server = it.next().unwrap_or("");
        let share = it.next().unwrap_or("");
        let tail = it.next().unwrap_or("");
        if !server.is_empty() && !share.is_empty() {
            (format!("\\\\{server}\\{share}"), tail.to_string())
        } else {
            ("\\\\".to_string(), after.to_string())
        }
    } else if t.len() >= 2 && t.as_bytes()[1] == b':' && t.as_bytes()[0].is_ascii_alphabetic() {
        let mut p = t[..2].to_string();
        let r = &t[2..];
        if let Some(x) = r.strip_prefix('\\') { p.push('\\'); (p, x.to_string()) } else { (p, r.to_string()) }
    } else if let Some(x) = t.strip_prefix('\\') {
        ("\\".to_string(), x.to_string())
    } else {
        (String::new(), t)
    };
    let parts: Vec<&str> = rest.split('\\').filter(|p| !p.is_empty() && *p != ".").collect();
    let joined = parts.join("\\");
    let out = if prefix.is_empty() { joined } else if prefix.ends_with('\\') || joined.is_empty() { format!("{prefix}{joined}") } else { format!("{prefix}\\{joined}") };
    if out.is_empty() { ".".to_string() } else { out }
}

fn split_name_parent(path: &str) -> (String, String) {
    let norm = py_path_str(path);
    if norm == "." { return (String::new(), String::new()); }
    if norm.ends_with(':') || norm.ends_with('\\') { return (norm, String::new()); }
    if let Some(idx) = norm.rfind('\\') {
        let (p, rest) = norm.split_at(idx);
        let name = rest[1..].to_string();
        if p.is_empty() { return ("\\".to_string(), name); }
        if p.ends_with(':') { return (format!("{p}\\"), name); }
        return (p.to_string(), name);
    }
    (String::new(), norm)
}

fn py_name(path: &Path) -> String {
    split_name_parent(&path.to_string_lossy()).1
}

fn strip_verbatim(text: String) -> String {
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") { format!(r"\\{rest}") }
    else if let Some(rest) = text.strip_prefix(r"\\?\") { rest.to_string() }
    else { text }
}

fn lexical_abs(path: &Path) -> PathBuf {
    let base = if path.is_absolute() { path.to_path_buf() } else { env::current_dir().unwrap_or_default().join(path) };
    let mut out = PathBuf::new();
    for comp in base.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => { out.pop(); }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn py_resolve(path: &Path) -> PathBuf {
    let abs = lexical_abs(path);
    if let Ok(canon) = fs::canonicalize(&abs) {
        return PathBuf::from(strip_verbatim(canon.to_string_lossy().into_owned()));
    }
    let mut tail: Vec<OsString> = Vec::new();
    let mut cur = abs;
    while !exists(&cur) {
        let Some(name) = cur.file_name().map(|n| n.to_os_string()) else { break };
        tail.push(name);
        if !cur.pop() { break; }
    }
    let mut out = match fs::canonicalize(&cur) {
        Ok(canon) => PathBuf::from(strip_verbatim(canon.to_string_lossy().into_owned())),
        Err(_) => cur,
    };
    for part in tail.iter().rev() { out.push(part); }
    out
}

fn expanduser(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    let rest = if text == "~" { Some("") } else { text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) };
    let Some(rest) = rest else { return path };
    let home = if let Some(profile) = env::var_os("USERPROFILE") {
        Some(PathBuf::from(profile))
    } else {
        match (env::var_os("HOMEDRIVE"), env::var_os("HOMEPATH")) {
            (Some(drive), Some(hp)) => { let mut p = PathBuf::from(drive); p.push(hp); Some(p) }
            _ => None,
        }
    };
    match home {
        Some(base) if rest.is_empty() => base,
        Some(base) => base.join(rest),
        None => path,
    }
}

fn eq_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    { a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()) }
    #[cfg(not(windows))]
    { a == b }
}

fn value_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) => if n.is_f64() { "float" } else { "int" },
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(o) => if o.contains_key("$path") { "WindowsPath" } else { "dict" },
    }
}

fn path_from_value(v: &Value) -> Result<PathBuf, String> {
    match v {
        Value::String(s) => Ok(PathBuf::from(py_path_str(s))),
        Value::Object(o) => {
            if let Some(Value::String(s)) = o.get("$path") { Ok(PathBuf::from(py_path_str(s))) }
            else { Err(format!("TypeError: argument should be a str or an os.PathLike object where __fspath__ returns a str, not '{}'", value_type_name(v))) }
        }
        _ => Err(format!("TypeError: argument should be a str or an os.PathLike object where __fspath__ returns a str, not '{}'", value_type_name(v))),
    }
}

fn py_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|x| x != 0.0 && !x.is_nan()).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => {
            if o.len() == 1 && o.contains_key("$object")
                && let Some(Value::Object(inner)) = o.get("$object") { return !inner.is_empty(); }
            !o.is_empty()
        }
    }
}

fn py_float_str(x: f64) -> String {
    if x.is_nan() { "nan".to_string() }
    else if x.is_infinite() { if x > 0.0 { "inf".to_string() } else { "-inf".to_string() } }
    else if x.fract() == 0.0 && x.abs() < 1e16 { format!("{:.1}", x) }
    else { format!("{x}") }
}

fn py_repr_value(v: &Value) -> String {
    match v {
        Value::String(s) => format!("'{}'", s.replace('\'', "\\'")),
        _ => entry_to_str(v),
    }
}

fn entry_to_str(v: &Value) -> String {
    match v {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() { i.to_string() }
            else if let Some(u) = n.as_u64() { u.to_string() }
            else { py_float_str(n.as_f64().unwrap_or(0.0)) }
        }
        Value::String(s) => s.clone(),
        Value::Array(items) => format!("[{}]", items.iter().map(py_repr_value).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => {
            if let Some(Value::String(s)) = o.get("$path") { py_path_str(s) }
            else if let Some(Value::Object(inner)) = o.get("$object") { entry_to_str(&Value::Object(inner.clone())) }
            else if o.contains_key("$num") { o.get("$num").and_then(Value::as_str).unwrap_or("nan").to_lowercase() }
            else { format!("{{{}}}", o.iter().map(|(k, x)| format!("'{k}': {}", py_repr_value(x))).collect::<Vec<_>>().join(", ")) }
        }
    }
}

fn collect_entry_strings(items: &Value) -> Result<Vec<String>, String> {
    if !py_truthy(items) { return Ok(Vec::new()); }
    match items {
        Value::String(s) => Ok(s.chars().map(|c| c.to_string()).collect()),
        Value::Array(a) => Ok(a.iter().map(entry_to_str).collect()),
        Value::Object(o) => {
            if let Some(Value::Object(inner)) = o.get("$object") {
                return Ok(inner.keys().cloned().collect());
            }
            if o.keys().any(|k| k.starts_with('$')) {
                return Err(format!("TypeError: '{}' object is not iterable", value_type_name(items)));
            }
            Ok(o.keys().cloned().collect())
        }
        _ => Err(format!("TypeError: '{}' object is not iterable", value_type_name(items))),
    }
}

fn log_line(message: &str) {
    let _ = writeln!(std::io::stderr(), "  .. {message}");
}

fn py_repr(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn find_candidate(paths: &[&str]) -> Option<PathBuf> {
    paths.iter().find(|p| is_file(Path::new(p))).map(PathBuf::from)
}

fn find_tool_impl(want: &str) -> Result<(String, PathBuf), String> {
    let want = want.trim().to_lowercase();
    if !want.is_empty() {
        let paths: &[&str] = if want == "7z" { &SEVEN_PATHS } else if want == "rar" { &RAR_PATHS } else {
            return Err(format!("archive.ArchiverMissing: unknown format {}; this packs with 7z or rar", py_repr(&want)));
        };
        if let Some(found) = find_candidate(paths) { return Ok((want, found)); }
        return Err(format!("archive.ArchiverMissing: {want} is not installed. Looked in: {}", paths.join(", ")));
    }
    if let Some(found) = find_candidate(&SEVEN_PATHS) { return Ok(("7z".to_string(), found)); }
    if let Some(found) = find_candidate(&RAR_PATHS) { return Ok(("rar".to_string(), found)); }
    Err(format!("archive.ArchiverMissing: no archiver is installed, so nothing can be packed. Install 7-Zip (looked in {}) or WinRAR (looked in {}), or pass --format.", SEVEN_PATHS.join(", "), RAR_PATHS.join(", ")))
}

fn merge_tree(source: &Path, dest: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = dest.join(entry.file_name());
        let meta = fs::metadata(&from)?;
        if meta.is_dir() { merge_tree(&from, &to)?; }
        else {
            if let Some(parent) = to.parent()
                && !parent.as_os_str().is_empty() { fs::create_dir_all(parent)?; }
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn stage_extras_impl(game: &Path, items: &Value, dry_run: bool) -> Result<Vec<String>, String> {
    let raws = collect_entry_strings(items)?;
    let mut wanted: Vec<PathBuf> = Vec::new();
    for raw in raws {
        let trimmed = raw.trim();
        if trimmed.is_empty() { continue; }
        let cleaned = trimmed.trim_matches('"');
        wanted.push(PathBuf::from(py_path_str(cleaned)));
    }
    if wanted.len() > MAX_EXTRAS {
        return Err(format!("archive.ExtrasError: {} extras given; a pack carries at most {MAX_EXTRAS}. Put the rest in a folder and add that.", wanted.len()));
    }
    let mut placed: Vec<String> = Vec::new();
    for source in wanted {
        let source = expanduser(source);
        if !exists(&source) {
            return Err(format!("archive.ExtrasError: extra not found: {}", py_path_str(&source.to_string_lossy())));
        }
        let name = py_name(&source);
        let dest = if name.is_empty() { game.to_path_buf() } else { game.join(&name) };
        let same = {
            let source_resolved = py_resolve(&source);
            let dest_resolved = py_resolve(&dest);
            eq_path(&source_resolved, game) || eq_path(&dest_resolved, &source_resolved)
        };
        if same {
            log_line(&format!("already in the game folder: {name}"));
            placed.push(name);
            continue;
        }
        if dry_run {
            log_line(&format!("would add {name} to {}", py_name(game)));
            placed.push(name);
            continue;
        }
        let outcome: std::io::Result<()> = (|| {
            if is_dir(&source) {
                merge_tree(&source, &dest)?;
            } else if is_file(&dest) && fs::read(&dest)? == fs::read(&source)? {
                log_line(&format!("already in place: {name}"));
            } else {
                if let Some(parent) = dest.parent()
                    && !parent.as_os_str().is_empty() { fs::create_dir_all(parent)?; }
                let target = if is_dir(&dest) { dest.join(&name) } else { dest.clone() };
                fs::copy(&source, &target)?;
            }
            Ok(())
        })();
        if let Err(err) = outcome {
            return Err(format!("archive.ExtrasError: could not add {name}: {err}"));
        }
        log_line(&format!("added {name}"));
        placed.push(name);
    }
    Ok(placed)
}

fn walk_sizes(game: &Path) -> (u64, u64) {
    fn rec(dir: &Path, files: &mut u64, size: &mut u64) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let meta = fs::metadata(&path);
            if meta.as_ref().map(|m| m.is_dir()).unwrap_or(false) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if EXCLUDE_DIRS.iter().any(|d| *d == name) { continue; }
                let symlink = entry.file_type().map(|t| t.is_symlink()).unwrap_or(false);
                if !symlink { rec(&path, files, size); }
            } else {
                let Ok(meta) = fs::metadata(&path) else { continue };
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

fn archive_value(archive: String, tool: String, files: u64, bytes_in: u64, notes: Vec<String>) -> Value {
    let attrs = Map::from_iter([
        ("archive".to_string(), Value::String(archive)),
        ("tool".to_string(), Value::String(tool)),
        ("files".to_string(), json!(files)),
        ("bytes_in".to_string(), json!(bytes_in)),
        ("notes".to_string(), Value::Array(notes.into_iter().map(Value::String).collect())),
    ]);
    Value::Object(Map::from_iter([
        ("$object".to_string(), Value::String("Archive".to_string())),
        ("attrs".to_string(), Value::Object(attrs)),
    ]))
}

fn format_commas_i64(value: i64) -> String {
    let negative = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) { out.push(','); }
        out.push(ch);
    }
    if negative { format!("-{out}") } else { out }
}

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

fn run_archiver(argv: &[String], game: &Path) -> Result<(i32, Vec<u8>, Vec<u8>), String> {
    // SPAWNS: 7z.exe or Rar.exe, as the original does
    let mut command = no_window(Program::new(&argv[0]));
    command.args(&argv[1..]).current_dir(game).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| format!("FileNotFoundError: {e}"))?;
    let out_pipe = child.stdout.take();
    let err_pipe = child.stderr.take();
    let out_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = out_pipe { let _ = pipe.read_to_end(&mut buf); }
        buf
    });
    let err_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = err_pipe { let _ = pipe.read_to_end(&mut buf); }
        buf
    });
    let deadline = Instant::now() + Duration::from_secs(3600);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("subprocess.TimeoutExpired: Command timed out after 3600 seconds".to_string());
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(err) => return Err(format!("OSError: {err}")),
        }
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    Ok((status.code().unwrap_or(-1), stdout, stderr))
}

/// Port of `available` (`archive.py:113`).
pub fn available() -> Result<Vec<Value>, String> {
    let catalog: [(&str, &[&str]); 2] = [("7z", &SEVEN_PATHS), ("rar", &RAR_PATHS)];
    let mut out = Vec::new();
    for (name, paths) in catalog {
        let found = find_candidate(paths).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        out.push(json!({"tool": name, "path": found, "extension": format!(".{name}"), "installed": !found.is_empty()}));
    }
    Ok(out)
}

/// Port of `find_tool` (`archive.py:123`).
///
/// `want` defaults to `""` in the source.
pub fn find_tool(want: String) -> Result<Value, String> {
    let (name, path) = find_tool_impl(&want)?;
    Ok(json!({"$tuple": [name, {"$path": path.to_string_lossy()}]}))
}

/// Port of `output_name` (`archive.py:154`).
///
/// `tag` defaults to `""` in the source.
pub fn output_name(game_dir: PathBuf, tool: String, tag: String) -> Result<PathBuf, String> {
    let (parent, name) = split_name_parent(&game_dir.to_string_lossy());
    let label = if tag.is_empty() { TAG } else { &tag };
    let file = format!("{name} {label}.{tool}");
    let has_drive = file.chars().nth(1) == Some(':');
    let result = if parent.is_empty() || has_drive {
        PathBuf::from(file)
    } else {
        Path::new(&parent).join(file)
    };
    Ok(PathBuf::from(py_path_str(&result.to_string_lossy())))
}

/// Port of `stage_extras` (`archive.py:169`).
///
/// `dry_run` defaults to `False` in the source.
pub fn stage_extras(game_dir: Value, items: Value, dry_run: bool) -> Result<Vec<String>, String> {
    let game = py_resolve(&expanduser(path_from_value(&game_dir)?));
    stage_extras_impl(&game, &items, dry_run)
}

/// Port of `build` (`archive.py:286`).
///
/// `out_path` defaults to `""` in the source.
///
/// `tool` defaults to `""` in the source.
///
/// `dry_run` defaults to `False` in the source.
///
/// `tag` defaults to `""` in the source.
///
/// `extras` defaults to `None` in the source.
pub fn build(game_dir: Value, out_path: Value, tool: String, dry_run: bool, tag: String, extras: Option<Value>) -> Result<Value, String> {
    let game = py_resolve(&expanduser(path_from_value(&game_dir)?));
    if !is_dir(&game) {
        return Err(format!("FileNotFoundError: {} is not a folder", py_path_str(&game.to_string_lossy())));
    }
    let mut notes: Vec<String> = Vec::new();
    if !is_file(&game.join(".zaku-fix.json")) {
        return Err(format!("SystemExit: {} has no patch in it -- no .zaku-fix.json, so nothing was changed here and an archive would be a copy of the game rather than a crack. Run `zaku fix {}` first, or point this at a folder that has been patched.", py_path_str(&game.to_string_lossy()), py_path_str(&game.to_string_lossy())));
    }
    let added = stage_extras_impl(&game, extras.as_ref().unwrap_or(&Value::Null), dry_run)?;
    if !added.is_empty() {
        notes.push(format!("{} extra(s) carried in: {}", added.len(), added.join(", ")));
    }
    let (name, exe) = find_tool_impl(&tool)?;
    let dest = if py_truthy(&out_path) {
        let raw = path_from_value(&out_path)?;
        PathBuf::from(py_path_str(&expanduser(raw).to_string_lossy()))
    } else {
        output_name(game.clone(), name.clone(), tag.clone())?
    };
    let (files, size) = walk_sizes(&game);
    if files == 0 {
        return Err(format!("SystemExit: {} has no files in it", py_path_str(&game.to_string_lossy())));
    }
    if exists(&dest) && !dry_run {
        return Err(format!("SystemExit: {} already exists. Move it or point --out somewhere else; this will not overwrite an archive.", py_path_str(&dest.to_string_lossy())));
    }
    let mib = format_commas_i64((size / (1 << 20)) as i64);
    if dry_run {
        log_line(&format!("would pack {files} files ({mib} MiB) with {name} into {}", py_path_str(&dest.to_string_lossy())));
        for note in &notes { log_line(&format!("  {note}")); }
        return Ok(archive_value(py_path_str(&dest.to_string_lossy()), name, files, size, notes));
    }
    let dest_text = py_path_str(&dest.to_string_lossy());
    let argv: Vec<String> = if name == "rar" {
        vec![exe.to_string_lossy().into_owned(), "a".to_string(), "-r".to_string(), "-y".to_string(), RAR_LEVEL.to_string(), dest_text.clone(), ".\\".to_string()]
    } else {
        vec![exe.to_string_lossy().into_owned(), "a".to_string(), format!("-mx={SEVEN_LEVEL}"), "-y".to_string(), dest_text.clone(), ".".to_string()]
    };
    log_line(&format!("packing {files} files ({mib} MiB) with {name}"));
    let (code, stdout, stderr) = run_archiver(&argv, &game)?;
    if code != 0 {
        let chosen = if !stderr.is_empty() { stderr } else if !stdout.is_empty() { stdout } else { Vec::new() };
        let text = String::from_utf8_lossy(&chosen).into_owned();
        let trimmed = text.trim();
        let tail = trimmed.lines().last().unwrap_or("no message");
        return Err(format!("SystemExit: {name} exited {code}: {tail}"));
    }
    let made = fs::metadata(&dest).map_err(|e| format!("FileNotFoundError: {e}"))?.len();
    let ratio = if made > 0 { size as f64 / made as f64 } else { 0.0 };
    let detail = if ratio > 0.0 { format!("from {ratio:.2}:1") } else { String::new() };
    log_line(&format!("{} - {:.1} MiB, {}", py_name(&dest), made as f64 / (1u64 << 20) as f64, detail));
    Ok(archive_value(dest_text, name, files, size, notes))
}

} // mod inner

pub use inner::*;
