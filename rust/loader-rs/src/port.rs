//! The Rust port of `loader/`.
//!
//! Builds the coldloader through the local MSVC toolchain, or reports what is
//! vendored under `vendor/loader/`. Recordings use the stub tools in `fixtures/`.

#![forbid(unsafe_code)]

#[rustfmt::skip]
mod inner {

use std::collections::HashSet;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command as Program, Stdio}; // SPAWNS: vswhere and cmd.exe, as the original does
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TARGET_NAME: &str = "coldloader.dll";
#[rustfmt::skip]
const FLAGS: [&str; 10] = ["/nologo", "/c", "/W4", "/WX", "/O2", "/MT", "/GS", "/DUNICODE", "/D_UNICODE", "/DWIN32_LEAN_AND_MEAN"];
const LINK_FLAGS: [&str; 4] = ["/nologo", "/DLL", "/INCREMENTAL:NO", "/Brepro"];
const MAX_EXE_BYTES: usize = 512 << 20;
const NO_TOOLCHAIN: &str = "no MSVC toolchain found: install the Visual Studio Build Tools with the C++ workload. The loader is built from source here on purpose -- a vendored binary nobody can rebuild is not the same artifact as the source beside it.";

fn repo_root() -> &'static str {
    static ROOT: OnceLock<String> = OnceLock::new();
    ROOT.get_or_init(|| {
        let mut starts = Vec::new();
        if let Ok(cwd) = env::current_dir() { starts.push(cwd); }
        if let Ok(exe) = env::current_exe() { starts.push(exe); }
        for arg in env::args_os().skip(1) { let path = PathBuf::from(arg); if path.exists() { starts.push(path); } }
        for start in starts { if let Some(found) = walk_up(&start) { return found; } }
        ".".to_string()
    })
}

fn walk_up(start: &Path) -> Option<String> {
    let mut current = if start.is_dir() { start.to_path_buf() } else { start.parent()?.to_path_buf() };
    for _ in 0..12 {
        if current.join("loader").join("build.py").is_file()
            || (current.join("vendor").join("loader").is_dir() && current.join("loader").join("coldloader.c").is_file()) {
            return Some(clean_path(&current));
        }
        current = current.parent()?.to_path_buf();
    }
    None
}

fn clean_path(path: &Path) -> String {
    let absolute = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = absolute.to_string_lossy();
    let stripped = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") { format!(r"\\{rest}") }
        else if let Some(rest) = raw.strip_prefix(r"\\?\") { rest.to_string() }
        else { raw.into_owned() };
    py_path(&stripped)
}

#[cfg(windows)]
fn py_path(text: &str) -> String {
    let text = text.replace('/', "\\");
    if text.is_empty() { return ".".into(); }
    let mut rest = text.as_str();
    let mut anchor = String::new();
    let mut rooted = false;
    if rest.starts_with("\\\\?\\") || rest.starts_with("\\\\.\\") { anchor = rest[..4].into(); rest = &rest[4..]; }
    else if let Some(after) = rest.strip_prefix("\\\\") {
        let mut parts = after.splitn(3, '\\');
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        if !server.is_empty() && !share.is_empty() { anchor = format!("\\\\{server}\\{share}"); rest = parts.next().unwrap_or(""); rooted = true; }
        else { anchor = "\\\\".into(); rest = after; rooted = true; }
    }
    if anchor.is_empty() {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() { anchor = rest[..2].into(); rest = &rest[2..]; rooted = rest.starts_with('\\'); }
        else if rest.starts_with('\\') { rooted = true; }
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('\\') { match part { "" | "." => {} ".." => parts.push(".."), other => parts.push(other) } }
    let unc = anchor.starts_with("\\\\") && !anchor.starts_with("\\\\?\\") && !anchor.starts_with("\\\\.\\");
    let mut out = anchor;
    if rooted && !unc { out.push('\\'); }
    if unc && !parts.is_empty() { out.push('\\'); }
    out.push_str(&parts.join("\\"));
    if out.is_empty() { ".".into() } else { out }
}

#[cfg(not(windows))]
fn py_path(text: &str) -> String {
    if text.is_empty() { return ".".into(); }
    let rooted = text.starts_with('/');
    let double = text.starts_with("//") && !text.starts_with("///");
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split('/') { match part { "" | "." => {} ".." => parts.push(".."), other => parts.push(other) } }
    let mut out = String::new();
    if double { out.push('/'); }
    if rooted { out.push('/'); }
    out.push_str(&parts.join("/"));
    if out.is_empty() { "/".into() } else { out }
}

fn vendor_dir() -> PathBuf { PathBuf::from(repo_root()).join("vendor").join("loader") }
fn source_file() -> PathBuf { PathBuf::from(repo_root()).join("loader").join("coldloader.c") }

enum RunFail { Io(std::io::Error), Timeout }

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

fn run_capture(argv: &[OsString], cwd: Option<&Path>, timeout: Duration) -> Result<(i32, Vec<u8>, Vec<u8>), RunFail> {
    // SPAWNS: vswhere and cmd.exe, as the original does
    let mut command = no_window(Program::new(&argv[0]));
    command.args(&argv[1..]);
    if let Some(dir) = cwd { command.current_dir(dir); }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    // SPAWNS: vswhere and cmd.exe, as the original does
    let mut child = command.spawn().map_err(RunFail::Io)?;
    let (mut out_pipe, mut err_pipe) = match (child.stdout.take(), child.stderr.take()) {
        (Some(out), Some(err)) => (out, err),
        _ => return Err(RunFail::Io(std::io::Error::other("failed to capture child streams"))),
    };
    let out_reader = std::thread::spawn(move || { let mut bytes = Vec::new(); let _ = out_pipe.read_to_end(&mut bytes); bytes });
    let err_reader = std::thread::spawn(move || { let mut bytes = Vec::new(); let _ = err_pipe.read_to_end(&mut bytes); bytes });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= timeout { let _ = child.kill(); let _ = child.wait(); return Err(RunFail::Timeout); }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(RunFail::Io(error)),
        }
    };
    let stdout = out_reader.join().map_err(|_| RunFail::Io(std::io::Error::other("stdout reader failed")))?;
    let stderr = err_reader.join().map_err(|_| RunFail::Io(std::io::Error::other("stderr reader failed")))?;
    Ok((status.code().unwrap_or(-1), stdout, stderr))
}

#[cfg_attr(not(windows), expect(dead_code, reason = "Windows-only toolchain lookup"))]
fn which(name: &str) -> Option<PathBuf> {
    if name.contains(['\\', '/']) { let path = PathBuf::from(name); return path.is_file().then_some(path); }
    let path = env::var_os("PATH")?;
    let pathext = env::var("PATHEXT").ok().filter(|value| !value.is_empty()).unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".to_string());
    let exts: Vec<String> = pathext.split(';').filter(|ext| !ext.is_empty()).map(str::to_string).collect();
    let lowered = name.to_ascii_lowercase();
    let files: Vec<String> = if exts.iter().any(|ext| lowered.ends_with(&ext.to_ascii_lowercase())) { vec![name.to_string()] }
        else { exts.iter().map(|ext| format!("{name}{ext}")).collect() };
    for raw in env::split_paths(&path) {
        let text = raw.to_string_lossy();
        let trimmed = text.trim_matches('"');
        let dir = if trimmed.is_empty() { PathBuf::from(".") } else { PathBuf::from(trimmed) };
        for file in &files {
            let candidate = dir.join(file);
            if fs::metadata(&candidate).map(|meta| meta.is_file()).unwrap_or(false) { return Some(candidate); }
        }
    }
    None
}

fn normalize_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' { if chars.peek() == Some(&'\n') { chars.next(); } out.push('\n'); } else { out.push(ch); }
    }
    out
}

fn decode_text(bytes: &[u8]) -> String { normalize_newlines(&String::from_utf8_lossy(bytes)) }

#[cfg_attr(not(windows), expect(dead_code, reason = "Windows-only toolchain lookup"))]
fn find_vcvarsall_in(base: &str, found: &mut Vec<PathBuf>) {
    let root = Path::new(base);
    if !root.is_dir() { return; }
    let mut seen = HashSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let key = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !seen.insert(key) { continue; }
        let candidate = dir.join("VC").join("Auxiliary").join("Build").join("vcvarsall.bat");
        if candidate.is_file() { found.push(candidate); }
        if let Ok(entries) = fs::read_dir(&dir) {
            let mut children: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
            children.sort();
            stack.extend(children);
        }
    }
}

fn version_of(text: &str) -> Vec<u64> {
    let mut parts = Vec::new();
    let mut current: Option<u64> = None;
    for ch in text.chars() {
        if ch.is_numeric() {
            let value = ch.to_digit(10).map(u64::from).unwrap_or(0);
            current = Some(current.unwrap_or(0).saturating_mul(10).saturating_add(value));
        } else if let Some(number) = current.take() { parts.push(number); }
    }
    if let Some(number) = current { parts.push(number); }
    parts
}

fn python_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            c if c == quote => { out.push('\\'); out.push(c); }
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if !py_printable(c) => {
                let code = c as u32;
                if code < 0x100 { out.push_str(&format!("\\x{code:02x}")); }
                else if code < 0x10000 { out.push_str(&format!("\\u{code:04x}")); }
                else { out.push_str(&format!("\\U{code:08x}")); }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn py_printable(ch: char) -> bool {
    if ch == ' ' { return true; }
    if ch.is_control() || ch.is_whitespace() { return false; }
    let code = ch as u32;
    !matches!(code,
        0x00AD | 0x061C | 0x06DD | 0x070F | 0x08E2 | 0x180E | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD
        | 0x0600..=0x0605 | 0x0890..=0x0891 | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064
        | 0x2066..=0x206F | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE007F
        | 0xE01F0..=0xE0FFF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD)
}

/// Port of `vcvarsall` (`loader/build.py:79`). The toolchain lookup is
/// Windows-only; every other host refuses with the original wording.
#[cfg(windows)]
pub fn vcvarsall() -> Result<PathBuf, String> {
    let mut found: Vec<PathBuf> = Vec::new();
    if let Some(vswhere) = which("vswhere") {
        let argv: Vec<OsString> = [
            vswhere.to_string_lossy().into_owned(), "-latest".into(), "-products".into(), "*".into(),
            "-requires".into(), "Microsoft.VisualStudio.Component.VC.Tools.x86.x64".into(),
            "-find".into(), r"VC\Auxiliary\Build\vcvarsall.bat".into(),
        ].into_iter().map(OsString::from).collect();
        if let Ok((_code, stdout, _stderr)) = run_capture(&argv, None, Duration::from_secs(60)) {
            for line in decode_text(&stdout).split('\n') {
                let candidate = PathBuf::from(line.trim());
                if candidate.is_file() { found.push(candidate); }
            }
        }
    }
    if found.is_empty() {
        find_vcvarsall_in(r"C:\Program Files\Microsoft Visual Studio", &mut found);
        find_vcvarsall_in(r"C:\Program Files (x86)\Microsoft Visual Studio", &mut found);
    }
    let mut best: Option<(PathBuf, Vec<u64>)> = None;
    for path in found {
        let key = version_of(&path.to_string_lossy());
        if best.as_ref().is_none_or(|(_, top)| key > *top) { best = Some((path, key)); }
    }
    match best {
        Some((path, _)) => Ok(path),
        None => Err(format!("SystemExit: {NO_TOOLCHAIN}")),
    }
}

#[cfg(not(windows))]
fn vcvarsall() -> Result<PathBuf, String> {
    Err(format!("SystemExit: {NO_TOOLCHAIN}"))
}

#[cfg_attr(not(windows), expect(dead_code, reason = "Windows-only toolchain lookup"))]
fn os_error_text(error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    let kind = match error.kind() { ErrorKind::NotFound => "FileNotFoundError", ErrorKind::PermissionDenied => "PermissionError", _ => "OSError" };
    format!("{kind}: {error}")
}

fn make_temp_dir() -> Result<PathBuf, String> {
    let base = env::temp_dir();
    for attempt in 0u32..1000 {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|duration| duration.as_nanos()).unwrap_or(0);
        let dir = base.join(format!("zaku-loader-{:x}{:x}", nanos, std::process::id().wrapping_add(attempt)));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(os_error_text(&error)),
        }
    }
    Err("OSError: could not create temporary directory".to_string())
}

/// Port of `build` (`loader/build.py:118`).
pub fn build(arch: String) -> Result<PathBuf, String> {
    if arch != "x86" && arch != "x64" { return Err(format!("SystemExit: arch must be x86 or x64, not {}", python_repr(&arch))); }
    let target = vendor_dir().join(&arch);
    fs::create_dir_all(&target).map_err(|error| os_error_text(&error))?;
    let work = make_temp_dir()?;
    let result = build_in_temp(&arch, &target, &work);
    let _ = fs::remove_dir_all(&work);
    result
}

#[cfg_attr(not(windows), expect(dead_code, reason = "Windows-only build step"))]
fn build_in_temp(arch: &str, target: &Path, work: &Path) -> Result<PathBuf, String> {
    let obj = work.join("coldloader.obj");
    let lib = work.join("coldloader.lib");
    let out = work.join(TARGET_NAME);
    let vcvars = vcvarsall()?;
    let script = format!(
        "@echo off\r\ncall \"{}\" {} >nul\r\nif errorlevel 1 exit /b 1\r\ncl.exe {} /Fo\"{}\" \"{}\"\r\nif errorlevel 1 exit /b 1\r\nlink.exe {} \"{}\" /OUT:\"{}\" /IMPLIB:\"{}\"\r\n",
        vcvars.display(), arch, FLAGS.join(" "), obj.display(), source_file().display(), LINK_FLAGS.join(" "), obj.display(), out.display(), lib.display()
    );
    let batch = work.join(format!("build-{arch}.cmd"));
    fs::write(&batch, script.replace('\n', "\r\n").as_bytes()).map_err(|error| os_error_text(&error))?;
    let argv: Vec<OsString> = vec![OsString::from("cmd.exe"), OsString::from("/c"), batch.into_os_string()];
    let (code, stdout, stderr) = match run_capture(&argv, Some(work), Duration::from_secs(600)) {
        Ok(result) => result,
        Err(RunFail::Io(error)) => return Err(os_error_text(&error)),
        Err(RunFail::Timeout) => return Err(format!("TimeoutExpired: Command {argv:?} timed out after 600 seconds")),
    };
    if code != 0 || !out.is_file() {
        return Err(format!("SystemExit: {arch} build failed (exit {code})\n{}\n{}", decode_text(&stdout), decode_text(&stderr)));
    }
    let dest = target.join(TARGET_NAME);
    fs::copy(&out, &dest).map_err(|error| os_error_text(&error))?;
    Ok(dest)
}

const MAX_IMPORT_DLLS: usize = 512;

struct Section { vaddr: u32, vsize: u32, raw_off: u32, raw_size: u32 }
struct PeFile { is_64: bool, sections: Vec<Section>, import_rva: u32, data: Vec<u8> }

fn read_u16(data: &[u8], at: usize) -> u16 { u16::from_le_bytes([data[at], data[at + 1]]) }
fn read_u32(data: &[u8], at: usize) -> u32 { u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) }

impl PeFile {
    fn load(path: &Path) -> Result<PeFile, String> {
        let data = fs::read(path).map_err(|error| os_error_text(&error))?;
        PeFile::from_bytes(data).map_err(|message| format!("PeError: {message}"))
    }

    fn from_bytes(data: Vec<u8>) -> Result<PeFile, String> {
        if data.len() > MAX_EXE_BYTES { return Err(format!("file is {} bytes, refusing to read it", comma(data.len() as u64))); }
        if data.len() < 0x40 || data[..2] != *b"MZ" { return Err("no MZ signature: not a PE file".to_string()); }
        let pe_off = read_u32(&data, 0x3C) as u64;
        if pe_off + 24 > data.len() as u64 || data[pe_off as usize..pe_off as usize + 4] != *b"PE\0\0" {
            return Err("no PE signature where e_lfanew points".to_string());
        }
        let coff = pe_off as usize + 4;
        let sections_count = read_u16(&data, coff + 2);
        let opt_size = read_u16(&data, coff + 16);
        let opt = coff + 20;
        if opt_size < 2 || opt + 2 > data.len() { return Err("truncated optional header".to_string()); }
        let magic = read_u16(&data, opt);
        let (is_64, dirs) = match magic {
            0x10B => (false, opt + 96),
            0x20B => (true, opt + 112),
            other => return Err(format!("unknown optional header magic 0x{other:04X}")),
        };
        let import_rva = if dirs + 8 * 2 <= data.len() { read_u32(&data, dirs + 8) } else { 0 };
        let table = opt + opt_size as usize;
        let mut sections = Vec::new();
        for i in 0..sections_count as usize {
            let at = table + i * 40;
            if at + 40 > data.len() { break; }
            sections.push(Section { vsize: read_u32(&data, at + 8), vaddr: read_u32(&data, at + 12), raw_size: read_u32(&data, at + 16), raw_off: read_u32(&data, at + 20) });
        }
        Ok(PeFile { is_64, sections, import_rva, data })
    }

    fn offset(&self, rva: u32) -> Option<usize> {
        for section in &self.sections {
            let low = u64::from(section.vaddr);
            let high = low + u64::from(section.vsize.max(section.raw_size));
            if low <= u64::from(rva) && u64::from(rva) < high {
                return Some(u64::from(section.raw_off) as usize + (u64::from(rva) - low) as usize);
            }
        }
        None
    }

    fn cstr(&self, at: usize, limit: usize) -> String {
        let end_limit = at.saturating_add(limit).min(self.data.len());
        let end = if at < self.data.len() {
            self.data[at..end_limit].iter().position(|byte| *byte == 0).map(|offset| at + offset).unwrap_or(end_limit)
        } else { end_limit };
        let slice = if at < end { &self.data[at..end] } else { &[] };
        slice.iter().map(|byte| *byte as char).collect()
    }

    fn imports(&self) -> Vec<String> {
        if self.import_rva == 0 { return Vec::new(); }
        let Some(base) = self.offset(self.import_rva) else { return Vec::new(); };
        let mut out = Vec::new();
        for i in 0..MAX_IMPORT_DLLS {
            let at = base + i * 20;
            if at + 20 > self.data.len() { break; }
            let oft = read_u32(&self.data, at);
            let name_rva = read_u32(&self.data, at + 12);
            let first_thunk = read_u32(&self.data, at + 16);
            if oft == 0 && name_rva == 0 && first_thunk == 0 { break; }
            let Some(off) = self.offset(name_rva) else { continue; };
            out.push(self.cstr(off, 260).to_lowercase());
        }
        out
    }
}

fn comma(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) { out.push(','); }
        out.push(ch);
    }
    out
}

/// Port of `report` (`loader/build.py:160`).
pub fn report(stdout: &mut String) -> Result<i64, String> {
    let vendor = vendor_dir();
    let mut problems: Vec<String> = Vec::new();
    for arch in ["x86", "x64"] {
        let want_64 = arch == "x64";
        let dll = vendor.join(arch).join(TARGET_NAME);
        if !dll.is_file() { problems.push(format!("{arch}/{TARGET_NAME} is not vendored")); continue; }
        let pe = match PeFile::load(&dll) {
            Ok(pe) => pe,
            Err(error) => {
                let reason = error.strip_prefix("PeError: ").unwrap_or(&error);
                problems.push(format!("{arch}/{TARGET_NAME} unreadable: {reason}"));
                continue;
            }
        };
        if pe.is_64 != want_64 { problems.push(format!("{arch}/{TARGET_NAME} is {}-bit", if pe.is_64 { "64" } else { "32" })); }
        let imports = pe.imports();
        let extra: Vec<&str> = imports.iter().map(String::as_str).filter(|name| *name != "kernel32.dll").collect();
        if !extra.is_empty() { problems.push(format!("{arch}/{TARGET_NAME} imports {}", extra.join(", "))); }
        let size = fs::metadata(&dll).map(|meta| meta.len()).map_err(|error| os_error_text(&error))?;
        stdout.push_str(&format!("{arch}/{TARGET_NAME}: {} bytes, {}-bit, imports {}\n", comma(size), if pe.is_64 { "64" } else { "32" }, imports.join(", ")));
    }
    for problem in &problems { stdout.push_str(&format!("!! {problem}\n")); }
    Ok(if problems.is_empty() { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_quotes_like_python() {
        assert_eq!(python_repr("x86"), "'x86'");
        assert_eq!(python_repr("X64"), "'X64'");
        assert_eq!(python_repr("a'b"), "\"a'b\"");
        assert_eq!(python_repr("a'\"b"), "'a\\'\"b'");
        assert_eq!(python_repr("a\nb"), "'a\\nb'");
        assert_eq!(python_repr("a\u{a0}b"), "'a\\xa0b'");
    }

    #[test]
    fn comma_groups_thousands() {
        assert_eq!(comma(0), "0");
        assert_eq!(comma(86016), "86,016");
        assert_eq!(comma(1234567), "1,234,567");
    }

    #[test]
    fn version_prefers_numbers_not_text() {
        assert!(version_of("18/BuildTools") > version_of("9/BuildTools"));
        assert_eq!(version_of("a2b34"), vec![2, 34]);
        assert_eq!(version_of("none"), Vec::<u64>::new());
    }

    #[test]
    fn newlines_normalize_like_python_text_mode() {
        assert_eq!(normalize_newlines("a\r\nb\rc\nd"), "a\nb\nc\nd");
    }

    #[test]
    fn build_refuses_other_arches_before_touching_disk() {
        assert_eq!(build("X64".to_string()).unwrap_err(), "SystemExit: arch must be x86 or x64, not 'X64'");
    }

    #[test]
    fn report_reads_vendored_loaders() {
        let mut out = String::new();
        let code = report(&mut out).expect("report");
        assert_eq!(code, 0);
        if out.contains("x86/coldloader.dll") {
            assert!(out.contains("32-bit"));
            assert!(out.contains("kernel32.dll"));
        }
    }
}

}

pub use inner::*;
