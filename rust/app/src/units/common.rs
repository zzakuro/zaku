//! Shared helpers for the native CLI glue: stderr/stdout formatting that matches
//! `log.py`, Python-style `json.dumps`, and `pathlib`-style path display.

use std::cell::RefCell;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use serde_json::Value;

pub const LINE_END: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// Prepares a child process to run with no console window on Windows. The
/// desktop app has no console, so without this every helper it starts opens a
/// command prompt.
pub fn no_window(command: std::process::Command) -> std::process::Command {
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

pub fn err_line(text: &str) {
    let mut out = std::io::stderr().lock();
    let body = text.replace("\r\n", "\n").replace('\n', LINE_END);
    let _ = out.write_all(body.as_bytes());
    let _ = out.write_all(LINE_END.as_bytes());
    let _ = out.flush();
}

type Sink = Box<dyn Fn(&str)>;

thread_local! {
    /// The calling thread's log sink, as `log.set_sink` installs. A job's log
    /// keeps every line, including notes, regardless of `--quiet`.
    static SINK: RefCell<Option<Sink>> = const { RefCell::new(None) };
}

/// Hand one already-formatted line to the calling thread's sink. `true` when a
/// sink took it, so a caller knows not to print the line itself.
pub fn sink_line(line: String) -> bool {
    to_sink(line)
}

fn to_sink(line: String) -> bool {
    SINK.with(|slot| match slot.borrow().as_ref() {
        Some(sink) => {
            sink(&line);
            true
        }
        None => false,
    })
}

pub struct SinkGuard {
    previous: Option<Sink>,
}

impl Drop for SinkGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        SINK.with(|slot| *slot.borrow_mut() = previous);
    }
}

/// Install a sink for the calling thread until the guard is dropped.
pub fn using_sink(sink: Sink) -> SinkGuard {
    let previous = SINK.with(|slot| slot.replace(Some(sink)));
    SinkGuard { previous }
}

pub fn note(quiet: bool, text: &str) {
    if to_sink(format!("  .. {text}")) {
        return;
    }
    if !quiet {
        err_line(&format!("  .. {text}"));
    }
}

pub fn warn(text: &str) {
    if to_sink(format!("  !! {text}")) {
        return;
    }
    err_line(&format!("  !! {text}"));
}

pub fn error(text: &str) {
    if to_sink(format!("  XX {text}")) {
        return;
    }
    err_line(&format!("  XX {text}"));
}

pub fn rule(quiet: bool, title: &str) {
    if !quiet {
        let dashes = 58usize.saturating_sub(title.chars().count());
        let line = format!("  .. -- {title} {}", "-".repeat(dashes));
        if to_sink(line) {
            return;
        }
        err_line(&format!("  .. -- {title} {}", "-".repeat(dashes)));
    }
}

static BANNER_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The `zaku <version> -- <elapsed>` line `main()` prints before every command.
/// Printed once per process; a child started by `auto` suppresses it.
pub fn banner(quiet: bool) {
    if std::env::var_os("ZAKU_INTERNAL_BANNER_DONE").is_some() {
        return;
    }
    if BANNER_DONE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    note(quiet, "zaku 0.1.0 -- 0s");
}

/// Python `print(text)` on stdout: line endings translated, one trailing newline.
pub fn out_line(text: &str) {
    let mut out = std::io::stdout().lock();
    let body = text.replace('\n', LINE_END);
    let _ = out.write_all(body.as_bytes());
    let _ = out.write_all(LINE_END.as_bytes());
    let _ = out.flush();
}

/// Writes a block that already ends with a newline (JSON), translating to CRLF on Windows.
pub fn out_text(text: &str) {
    let mut out = std::io::stdout().lock();
    let body = if cfg!(windows) {
        text.replace('\n', "\r\n")
    } else {
        text.to_string()
    };
    let _ = out.write_all(body.as_bytes());
    if !body.ends_with(LINE_END) {
        let _ = out.write_all(LINE_END.as_bytes());
    }
    let _ = out.flush();
}

/// The `usage:` block at the top of a help text, without the blank line after it.
pub fn usage_block(help: &str) -> &str {
    help.split("\n\n").next().unwrap_or(help).trim_end()
}

/// The root parser's `argparse` error for arguments that no parser accepted.
pub fn unrecognized_args(args: &[String]) -> ExitCode {
    let usage = usage_block(crate::help_text::TOP);
    err_line(&format!(
        "{usage}\nzaku: error: unrecognized arguments: {}",
        args.join(" ")
    ));
    ExitCode::from(2)
}

/// A subcommand parser's `argparse` error line, with its own usage block.
pub fn argument_error(command: &str, message: &str) -> ExitCode {
    let help = crate::help_text::subcommand(command).unwrap_or_default();
    err_line(&format!(
        "{}\nzaku {command}: error: {message}",
        usage_block(&help)
    ));
    ExitCode::from(2)
}

/// Python `int(token)` for an argparse value: sign, digits, single underscores between digits.
pub fn py_int(token: &str) -> Option<i64> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (sign, digits) = match trimmed.as_bytes()[0] {
        b'+' => ("", &trimmed[1..]),
        b'-' => ("-", &trimmed[1..]),
        _ => ("", trimmed),
    };
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
        || !digits.chars().all(|c| c.is_ascii_digit() || c == '_')
    {
        return None;
    }
    format!("{sign}{}", digits.replace('_', ""))
        .parse::<i64>()
        .ok()
}

/// Python `repr(text)` for a string: single quotes unless the text holds one and no double quote.
pub fn py_repr(text: &str) -> String {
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
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

pub fn env_str(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

pub fn home_dir() -> Option<String> {
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            return Some(profile);
        }
        if let Ok(homepath) = std::env::var("HOMEPATH") {
            let drive = std::env::var("HOMEDRIVE").unwrap_or_default();
            return Some(format!("{drive}{homepath}"));
        }
        None
    }
    #[cfg(not(windows))]
    {
        std::env::var("HOME").ok()
    }
}

/// `Path(raw).expanduser()` as a string: only the `~` and `~/...` forms.
pub fn expand_user(raw: &str) -> String {
    if raw == "~" {
        if let Some(home) = home_dir() {
            return home;
        }
        return raw.to_string();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = home_dir()
    {
        return format!("{home}/{rest}");
    }
    raw.to_string()
}

/// `str(pathlib.Path(raw))`: empty is `.`, trailing separators go, components join
/// with the host separator.
pub fn norm_path(raw: &str) -> String {
    let mut out = String::new();
    for part in Path::new(raw).components() {
        match part {
            Component::Prefix(prefix) => {
                out.push_str(&prefix.as_os_str().to_string_lossy());
            }
            Component::RootDir => out.push(std::path::MAIN_SEPARATOR),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.is_empty() && !out.ends_with(std::path::MAIN_SEPARATOR) {
                    out.push(std::path::MAIN_SEPARATOR);
                }
                out.push_str("..");
            }
            Component::Normal(name) => {
                if !out.is_empty() && !out.ends_with(std::path::MAIN_SEPARATOR) {
                    out.push(std::path::MAIN_SEPARATOR);
                }
                out.push_str(&name.to_string_lossy());
            }
        }
    }
    if out.is_empty() { ".".to_string() } else { out }
}

/// `str(Path(base) / name)`.
pub fn join_path(base: &str, name: &str) -> String {
    let joined: PathBuf = Path::new(base).join(name);
    norm_path(&joined.to_string_lossy())
}

/// Python `json.dumps` string quoting: `ensure_ascii=True`, so non-ASCII escapes to `\uXXXX`.
pub fn py_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch if ch.is_ascii() => out.push(ch),
            ch if (ch as u32) <= 0xFFFF => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => {
                let mut units = [0u16; 2];
                for unit in ch.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{:04x}", unit));
                }
            }
        }
    }
    out.push('"');
    out
}

/// Python `json.dumps(value, indent=indent, sort_keys=False, default=str)`.
pub fn py_json(value: &Value, indent: usize, level: usize, out: &mut String) {
    match value {
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                out.push_str(&" ".repeat(indent * (level + 1)));
                py_json(item, indent, level + 1, out);
                if i + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&" ".repeat(indent * level));
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            let len = map.len();
            for (i, (key, item)) in map.iter().enumerate() {
                out.push_str(&" ".repeat(indent * (level + 1)));
                out.push_str(&py_quote(key));
                out.push_str(": ");
                py_json(item, indent, level + 1, out);
                if i + 1 < len {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&" ".repeat(indent * level));
            out.push('}');
        }
        Value::String(text) => out.push_str(&py_quote(text)),
        other => out.push_str(&serde_json::to_string(other).unwrap_or_default()),
    }
}
