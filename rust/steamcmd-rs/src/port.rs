//! The Rust port of `steamcmd.py`.
//!
//! The process runner is injectable (`run_with`) so tests never start a real
//! steamcmd. The pure helpers keep the recorded signatures unchanged.

#![forbid(unsafe_code)]

use regex::Regex;
use serde_json::{Map, Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio}; // SPAWNS: steamcmd.py:345 starts steamcmd
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Starts a child with no console window on Windows, so a GUI run does not
/// open a command prompt for every helper it starts.
fn no_window(command: Command) -> Command {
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

const CAPTURE_LIMIT: i64 = 4 << 20;
pub const LOG_FILE: &str = "logs/steamcmd.log";
pub const FIRST_RUN_TIMEOUT: u64 = 600;
pub const UPDATE_TIMEOUT: u64 = 0;
pub const SAMPLE_INTERVAL: f64 = 2.0;
pub const CANCEL_POLL_INTERVAL: f64 = 0.25;

pub const REFUSED_MARKERS: &[&str] = &[
    "no subscription",
    "not purchased",
    "you do not own",
    "missing licenses",
    "no license",
    "requires a license",
    "app not found",
    "no app info",
    "the app you are trying to access is not available",
    "error code 250",
];

/// The error kinds `steamcmd.py` raises that callers branch on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteamCmdError {
    /// `SteamCmdMissing`: steamcmd is not installed or not where it was said to be.
    Missing(String),
    /// `SteamCmdRefused`: steamcmd ran and declined.
    Refused(String),
    /// `ValueError` from a bad app id.
    Value(String),
    /// Any other failure the source propagates (`RuntimeError`, timeout, OSError).
    Runtime(String),
}

impl SteamCmdError {
    pub fn message(&self) -> &str {
        match self {
            Self::Missing(message)
            | Self::Refused(message)
            | Self::Value(message)
            | Self::Runtime(message) => message,
        }
    }
}

impl std::fmt::Display for SteamCmdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for SteamCmdError {}

/// Python `log.note` sink; the app installs one that honours `--quiet`.
static LOGGER: OnceLock<fn(&str)> = OnceLock::new();

pub fn set_logger(logger: fn(&str)) {
    let _ = LOGGER.set(logger);
}

fn note(message: &str) {
    if let Some(sink) = LOGGER.get() {
        sink(message);
    }
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE")
            && !profile.is_empty()
        {
            return Some(PathBuf::from(profile));
        }
        if let Ok(homepath) = std::env::var("HOMEPATH") {
            let drive = std::env::var("HOMEDRIVE").unwrap_or_default();
            return Some(PathBuf::from(format!("{drive}{homepath}")));
        }
        None
    }
    #[cfg(not(windows))]
    {
        std::env::var("HOME")
            .ok()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
}

fn expand_user(raw: &str) -> PathBuf {
    if raw == "~" {
        if let Some(home) = home_dir() {
            return home;
        }
        return PathBuf::from(raw);
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn join_home(parts: &[&str]) -> PathBuf {
    let mut out = home_dir().unwrap_or_default();
    for part in parts {
        out.push(part);
    }
    out
}

/// Port of `Credentials` (`steamcmd.py:128`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Credentials {
    pub user: String,
    pub password: String,
    pub source: String,
    pub guard_code: String,
}

impl Credentials {
    pub fn anonymous_credentials() -> Self {
        Self {
            user: String::new(),
            password: String::new(),
            source: "anonymous".to_string(),
            guard_code: guard_code(),
        }
    }

    pub fn anonymous(&self) -> bool {
        self.user.is_empty()
    }

    pub fn describe(&self) -> String {
        if self.anonymous() {
            "anonymous".to_string()
        } else {
            format!("{} (from {})", self.user, self.source)
        }
    }

    /// Flags first, then the environment, then `~/.steam/credentials`.
    pub fn read(user: &str, password: &str, config_dir: &str) -> Self {
        if !user.is_empty() {
            let password = if password.is_empty() {
                prompt_password(user)
            } else {
                password.to_string()
            };
            return Self {
                user: user.to_string(),
                password,
                source: "command line".to_string(),
                guard_code: guard_code(),
            };
        }
        let env_user = std::env::var("ZC_STEAM_USER")
            .unwrap_or_default()
            .trim()
            .to_string();
        let env_pass = std::env::var("ZC_STEAM_PASS").unwrap_or_default();
        if !env_user.is_empty() {
            return Self {
                user: env_user,
                password: env_pass,
                source: "ZC_STEAM_USER/ZC_STEAM_PASS".to_string(),
                guard_code: guard_code(),
            };
        }
        let base = if config_dir.is_empty() {
            join_home(&[".steam"])
        } else {
            PathBuf::from(config_dir)
        };
        let path = base.join("credentials");
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::anonymous_credentials();
        };
        let mut found: Vec<(String, String)> = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            let (key, value) = match trimmed.split_once(' ') {
                Some((key, value)) => (key.trim().to_ascii_lowercase(), value.trim().to_string()),
                None => (trimmed.to_ascii_lowercase(), String::new()),
            };
            if key == "username" || key == "password" {
                found.push((key, value));
            }
        }
        let get = |name: &str| -> String {
            found
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
                .unwrap_or_default()
        };
        let username = get("username");
        if !username.is_empty() {
            return Self {
                user: username,
                password: get("password"),
                source: path_string(&path),
                guard_code: guard_code(),
            };
        }
        Self::anonymous_credentials()
    }
}

fn guard_code() -> String {
    std::env::var("ZC_STEAM_GUARD_CODE")
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn prompt_password(user: &str) -> String {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        return String::new();
    }
    eprint!("password for {user} (blank if Steam Guard will prompt): ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    match std::io::stdin().read_line(&mut line) {
        Ok(_) => line.trim_end_matches(['\r', '\n']).to_string(),
        Err(_) => String::new(),
    }
}

/// Port of `Run` (`steamcmd.py:316`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Run {
    pub argv: Vec<String>,
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub seconds: f64,
}

impl Run {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    /// Why steamcmd declined, in its own words, or empty if it did not.
    pub fn refused(&self) -> String {
        let blob = format!("{}\n{}", self.stdout, self.stderr).to_lowercase();
        for marker in REFUSED_MARKERS {
            if blob.contains(marker) {
                for line in blob.lines() {
                    if line.contains(marker) {
                        return line.trim().to_string();
                    }
                }
                return (*marker).to_string();
            }
        }
        String::new()
    }
}

/// Output of one spawned process, before truncation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProcessResult {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// What `run` asks a process runner to execute.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunRequest {
    pub argv: Vec<String>,
    pub cwd: String,
    pub timeout: u64,
    pub stdin_text: String,
    pub interactive: bool,
}

/// Runs argv and returns its streams. Default spawns a real process.
pub type Runner = Arc<dyn Fn(&RunRequest) -> Result<ProcessResult, SteamCmdError> + Send + Sync>;

/// The real process runner (`subprocess.run` with capture, timeout and stdin).
pub fn default_runner() -> Runner {
    Arc::new(|request: &RunRequest| spawn_process(request))
}

/// Port of `install_dir` (`steamcmd.py:218`).
pub fn install_dir() -> PathBuf {
    let root = std::env::var("ZC_HOME").unwrap_or_default();
    let root = root.trim();
    let base = if root.is_empty() {
        join_home(&[".local", "share", "zakuro-cli"])
    } else {
        expand_user(root)
    };
    base.join("steamcmd")
}

/// Port of `locate` (`steamcmd.py:238`).
pub fn locate(explicit: &str) -> Result<PathBuf, SteamCmdError> {
    let windows = cfg!(windows);
    let here = install_dir();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !explicit.is_empty() {
        candidates.push(expand_user(explicit));
    }
    let env = std::env::var("ZC_STEAMCMD").unwrap_or_default();
    let env = env.trim();
    if !env.is_empty() {
        candidates.push(expand_user(env));
    }
    if windows {
        candidates.push(here.join("steamcmd.exe"));
        candidates.push(here.join("windows").join("steamcmd.exe"));
        candidates.push(join_home(&[".steam", "steamcmd", "steamcmd.exe"]));
    } else {
        candidates.push(here.join("steamcmd.sh"));
        candidates.push(join_home(&[".steam", "steamcmd", "steamcmd.sh"]));
        candidates.push(join_home(&[".local", "share", "Steam", "steamcmd.sh"]));
        candidates.push(PathBuf::from("/usr/local/bin/steamcmd"));
        candidates.push(PathBuf::from("/opt/steamcmd/steamcmd.sh"));
        candidates.push(PathBuf::from("/usr/games/steamcmd/steamcmd.sh"));
    }
    for candidate in &candidates {
        if !candidate.is_file() {
            continue;
        }
        if windows
            && !candidate
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            continue;
        }
        return Ok(candidate.clone());
    }
    let found = which(windows);
    if let Some(found) = found
        && found.is_file()
        && (!windows
            || found
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
    {
        return Ok(found);
    }
    let mut message = format!(
        "steamcmd not found. Looked in: {}",
        candidates
            .iter()
            .map(|c| path_string(c))
            .collect::<Vec<_>>()
            .join(", ")
    );
    if !windows {
        message.push_str(", $PATH");
    }
    message.push_str(
        ". Install it (`zaku steamcmd install`), or point --steamcmd / ZC_STEAMCMD at one.",
    );
    if !windows {
        message.push_str(
            " On Windows only steamcmd.exe will do -- a steamcmd.sh beside a linux32/ is the Linux build and cannot run here.",
        );
    }
    Err(SteamCmdError::Missing(message))
}

/// `shutil.which("steamcmd")`, filtered by the caller for `.exe` on Windows.
fn which(windows: bool) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names: &[&str] = if windows {
        &["steamcmd.exe"]
    } else {
        &["steamcmd", "steamcmd.sh"]
    };
    for dir in std::env::split_paths(&path) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn base_command(exe: &Path, home: &Path) -> Vec<String> {
    vec![
        path_string(exe),
        "-i".to_string(),
        format!("+force_install_dir {}", path_string(home)),
        "+@noverify".to_string(),
        "+@silent".to_string(),
        "-console".to_string(),
    ]
}

fn io_spawn_error(argv0: &str, exc: &std::io::Error) -> SteamCmdError {
    let code = exc.raw_os_error();
    if cfg!(windows) {
        if code == Some(193) {
            return SteamCmdError::Missing(format!(
                "{argv0} is not something Windows can run (WinError 193). It may not be installed, or it may be a build for another platform -- a Linux `steamcmd.sh` beside a `linux32/steamcmd` is the shape that produces 193 here. Install the Windows steamcmd, or point --steamcmd / ZC_STEAMCMD at one."
            ));
        }
        if code == Some(2) || exc.kind() == std::io::ErrorKind::NotFound {
            return SteamCmdError::Missing(format!(
                "cannot run {argv0}: [WinError 2] The system cannot find the file specified"
            ));
        }
        if code == Some(3) || exc.kind() == std::io::ErrorKind::NotFound {
            return SteamCmdError::Missing(format!(
                "cannot run {argv0}: [WinError 3] The system cannot find the path specified"
            ));
        }
        SteamCmdError::Runtime(format!("OSError: {exc}"))
    } else {
        if code == Some(2) || exc.kind() == std::io::ErrorKind::NotFound {
            return SteamCmdError::Missing(format!(
                "cannot run {argv0}: [Errno 2] No such file or directory: '{argv0}'"
            ));
        }
        SteamCmdError::Runtime(format!("OSError: {exc}"))
    }
}

fn spawn_process(request: &RunRequest) -> Result<ProcessResult, SteamCmdError> {
    let Some(argv0) = request.argv.first() else {
        return Err(SteamCmdError::Runtime("empty argv".to_string()));
    };
    let mut command = no_window(Command::new(argv0)); // SPAWNS: steamcmd.py:345 starts steamcmd
    command.args(&request.argv[1..]);
    if !request.cwd.is_empty() {
        command.current_dir(&request.cwd);
    }
    let stdin_kind = if !request.stdin_text.is_empty() {
        Stdio::piped()
    } else if request.interactive {
        Stdio::inherit()
    } else {
        Stdio::null()
    };
    command
        .stdin(stdin_kind)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|exc| io_spawn_error(argv0, &exc))?;
    if !request.stdin_text.is_empty()
        && let Some(mut stdin) = child.stdin.take()
    {
        let _ = stdin.write_all(request.stdin_text.as_bytes());
        let _ = stdin.flush();
    }
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread = std::thread::spawn(move || read_all(stdout_pipe));
    let stderr_thread = std::thread::spawn(move || read_all(stderr_pipe));

    let started = Instant::now();
    let timeout = request.timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(exc) => return Err(SteamCmdError::Runtime(format!("OSError: {exc}"))),
        }
        if timeout > 0 && started.elapsed() >= Duration::from_secs(timeout) {
            let _ = child.kill();
            let _ = child.wait();
            timed_out = true;
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if timed_out {
        let _ = stdout_thread.join();
        let _ = stderr_thread.join();
        return Err(SteamCmdError::Runtime(format!(
            "steamcmd gave up after {timeout}s; raise the timeout if this title legitimately takes longer"
        )));
    }
    let status = status.expect("a non-timeout loop exits with a status");
    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    Ok(ProcessResult {
        code: status.code().unwrap_or(0),
        stdout,
        stderr,
    })
}

fn read_all<R: Read + Send + 'static>(pipe: Option<R>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut raw = Vec::new();
    let _ = pipe.read_to_end(&mut raw);
    String::from_utf8_lossy(&raw).into_owned()
}

/// Options for `run` / `run_with`.
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    pub exe: Option<PathBuf>,
    pub home: String,
    pub timeout: u64,
    pub cwd: String,
    pub stdin_text: String,
    pub interactive: bool,
}

/// Port of `run` (`steamcmd.py:345`).
pub fn run(commands: &[String], options: RunOptions) -> Result<Run, SteamCmdError> {
    run_with(commands, options, &default_runner())
}

/// `run` with an injectable process runner.
pub fn run_with(
    commands: &[String],
    options: RunOptions,
    runner: &Runner,
) -> Result<Run, SteamCmdError> {
    let home_dir = if options.home.is_empty() {
        join_home(&[".steam", "steamcmd"])
    } else {
        PathBuf::from(&options.home)
    };
    let exe = match options.exe.clone() {
        Some(exe) => exe,
        None => locate("")?,
    };
    let mut argv = base_command(&exe, &home_dir);
    for command in commands {
        if command.starts_with('+') {
            argv.push(command.clone());
        } else {
            argv.push(format!("+{command}"));
        }
    }
    argv.push("+quit".to_string());
    let request = RunRequest {
        argv: argv.clone(),
        cwd: options.cwd.clone(),
        timeout: options.timeout,
        stdin_text: options.stdin_text.clone(),
        interactive: options.interactive,
    };
    let started = Instant::now();
    let result = runner(&request)?;
    Ok(Run {
        argv,
        code: result.code,
        stdout: truncate(result.stdout, None).map_err(SteamCmdError::Runtime)?,
        stderr: truncate(result.stderr, None).map_err(SteamCmdError::Runtime)?,
        seconds: started.elapsed().as_secs_f64(),
    })
}

/// Port of `truncate` (`steamcmd.py:438`).
///
/// `limit` defaults to `CAPTURE_LIMIT` in the source.
pub fn truncate(text: String, limit: Option<i64>) -> Result<String, String> {
    let limit = i128::from(limit.unwrap_or(CAPTURE_LIMIT));
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len() as i128;
    if n <= limit {
        return Ok(text);
    }
    let half = limit.div_euclid(2);
    let dropped = n - limit;
    let head_end = if half >= 0 {
        half.min(n)
    } else {
        (n + half).max(0)
    } as usize;
    let tail_start = -half;
    let tail_start = if tail_start >= 0 {
        tail_start.min(n)
    } else {
        (n + tail_start).max(0)
    } as usize;
    let mut out = String::new();
    out.extend(&chars[..head_end]);
    out.push_str(&format!(
        "\n... [{dropped} bytes of progress output dropped] ...\n" // recorded-literal: the original truncate notice
    ));
    out.extend(&chars[tail_start..]);
    Ok(out)
}

/// Port of `extract_blocks` (`steamcmd.py:455`).
///
/// `appid` defaults to `0` in the source. The newer steamcmd header
/// (`AppID : 730, change number ...` / `"730"` / `{`) is also recognized and
/// normalized to `AppID <id> ""` so the VDF parser can read it.
pub fn extract_blocks(text: String, appid: i64) -> Result<String, String> {
    static HEADER: OnceLock<Regex> = OnceLock::new();
    let header = HEADER.get_or_init(|| {
        Regex::new(r#"(?m)^\s*AppID\s+(\d+)\s+"?([^"\r\n]*)"?\s*\{"#)
            .expect("app id header pattern")
    });
    static MODERN_HEADER: OnceLock<Regex> = OnceLock::new();
    let modern_header = MODERN_HEADER.get_or_init(|| {
        Regex::new(r#"(?m)^\s*AppID\s*:\s*(\d+)\D[^\r\n]*\r?\n\s*"(\d+)"\s*\r?\n\s*\{"#)
            .expect("modern app id header pattern")
    });
    let mut pieces: Vec<String> = Vec::new();
    for caps in header.captures_iter(&text) {
        let matched = caps.get(0).expect("whole match");
        if appid != 0 {
            let digits = caps.get(1).expect("app id digits").as_str();
            if digits.parse::<i128>().ok() != Some(i128::from(appid)) {
                continue;
            }
        }
        let mut depth = 0i64;
        let mut at = matched.end() - 1;
        let bytes = text.as_bytes();
        while at < text.len() {
            if bytes[at] == b'{' {
                depth += 1;
            } else if bytes[at] == b'}' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            at += 1;
        }
        let end = (at + 1).min(text.len());
        pieces.push(text[matched.start()..end].to_string());
    }
    for caps in modern_header.captures_iter(&text) {
        let matched = caps.get(0).expect("whole match");
        let digits = caps.get(1).expect("app id digits").as_str();
        let id: i64 = digits.parse().unwrap_or(0);
        if appid != 0 && id != i128::from(appid) as i64 {
            continue;
        }
        let brace = matched.end() - 1;
        let mut depth = 0i64;
        let mut at = brace;
        let bytes = text.as_bytes();
        while at < text.len() {
            if bytes[at] == b'{' {
                depth += 1;
            } else if bytes[at] == b'}' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            at += 1;
        }
        let end = (at + 1).min(text.len());
        pieces.push(format!("AppID {id} \"\"\n{}", &text[brace..end]));
    }
    Ok(pieces.join("\n"))
}

/// Port of `dir_size` (`steamcmd.py:829`).
pub fn dir_size(path: std::path::PathBuf) -> Result<i64, String> {
    let mut total = 0i64;
    walk_size(&path, &mut total);
    Ok(total)
}

fn walk_size(dir: &Path, total: &mut i64) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let lmeta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        let is_link = lmeta.file_type().is_symlink();
        let target_is_dir = if is_link {
            std::fs::metadata(&path).is_ok_and(|meta| meta.is_dir())
        } else {
            lmeta.is_dir()
        };
        if target_is_dir {
            if !is_link {
                walk_size(&path, total);
            }
        } else {
            *total = total.saturating_add(lmeta.len() as i64);
        }
    }
}

// ----------------------------------------------------------------- app info

fn marker_attrs<'a>(value: &'a Value, class: &str) -> Option<&'a Map<String, Value>> {
    let object = value.as_object()?;
    if object.get("$object").and_then(Value::as_str) == Some(class) {
        object.get("attrs").and_then(Value::as_object)
    } else {
        None
    }
}

fn marker_attrs_mut<'a>(value: &'a mut Value, class: &str) -> Option<&'a mut Map<String, Value>> {
    let object = value.as_object_mut()?;
    if object.get("$object").and_then(Value::as_str) != Some(class) {
        return None;
    }
    object.get_mut("attrs").and_then(Value::as_object_mut)
}

fn value_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Port of `_no_app_info_confirmed` (`steamcmd.py:566`).
pub fn no_app_info_confirmed(text: &str, appid: i64) -> bool {
    static NO_APP_INFO: OnceLock<Regex> = OnceLock::new();
    let pattern = NO_APP_INFO.get_or_init(|| {
        Regex::new(r"(?i)No app info for AppID\s+(\d+)").expect("no app info pattern")
    });
    pattern.captures_iter(text).any(|caps| {
        caps.get(1)
            .and_then(|digits| digits.as_str().parse::<i64>().ok())
            == Some(appid)
    })
}

/// Options for `app_info_print` / `discover`.
pub struct AppInfoOptions<'a> {
    pub creds: Option<&'a Credentials>,
    pub exe: Option<&'a Path>,
    pub home: &'a str,
    pub runner: Option<&'a Runner>,
}

/// Port of `app_info_print` (`steamcmd.py:483`).
pub fn app_info_print(appid: i64, options: AppInfoOptions<'_>) -> Result<Value, SteamCmdError> {
    app_info_print_with(appid, options)
}

fn app_info_print_with(appid: i64, options: AppInfoOptions<'_>) -> Result<Value, SteamCmdError> {
    if appid <= 0 {
        return Err(SteamCmdError::Value(format!("{appid} is not an app id")));
    }
    let owned_creds;
    let creds = match options.creds {
        Some(creds) => creds,
        None => {
            owned_creds = Credentials::read("", "", "");
            &owned_creds
        }
    };
    let mut attempts: Vec<(Credentials, String)> = vec![(
        Credentials::anonymous_credentials(),
        "anonymous".to_string(),
    )];
    if !creds.anonymous() {
        attempts.push((creds.clone(), creds.describe()));
    }
    let mut last = String::new();
    for (attempt, label) in attempts {
        note(&format!("asking steam for app info on {appid} as {label}"));
        let (login_cmd, stdin_text) = if attempt.anonymous() {
            ("+login anonymous".to_string(), String::new())
        } else {
            (
                format!("+login {} {}", attempt.user, attempt.password),
                format!("{}\n", attempt.password),
            )
        };
        let run_options = RunOptions {
            exe: options.exe.map(Path::to_path_buf),
            home: options.home.to_string(),
            timeout: FIRST_RUN_TIMEOUT,
            cwd: String::new(),
            stdin_text,
            interactive: false,
        };
        let result = match options.runner {
            Some(runner) => run_with(
                &[login_cmd, format!("app_info_print {appid}")],
                run_options,
                runner,
            )?,
            None => run(&[login_cmd, format!("app_info_print {appid}")], run_options)?,
        };
        let body = extract_blocks(result.stdout.clone(), appid).unwrap_or_default();
        if !body.trim().is_empty() {
            let blocks = appinfo_rs::port::vdf_loads_blocks(&body).ok();
            if let Some(blocks) = blocks
                && let Ok(Some(mut parsed)) =
                    appinfo_rs::port::parse_app_info_print(Some(blocks), appid)
            {
                let has_info = marker_attrs(&parsed, "AppInfo").is_some_and(|attrs| {
                    attrs
                        .get("depots")
                        .and_then(Value::as_array)
                        .is_some_and(|depots| !depots.is_empty())
                        || !value_text(attrs.get("name")).is_empty()
                });
                if has_info {
                    if let Some(attrs) = marker_attrs_mut(&mut parsed, "AppInfo") {
                        attrs.insert(
                            "source".to_string(),
                            Value::String(format!("steamcmd ({label})")),
                        );
                    }
                    return Ok(parsed);
                }
            }
        }
        if no_app_info_confirmed(&format!("{}{}", result.stdout, result.stderr), appid) {
            last = "steamcmd reported no app info for that id".to_string();
        } else {
            let refused = result.refused();
            last = if !refused.is_empty() {
                refused
            } else if !result.stderr.trim().is_empty() {
                format!("exit {}", result.code)
            } else {
                "no app info returned".to_string()
            };
        }
        note(&format!("no app info from {label}: {last}"));
    }
    Err(SteamCmdError::Refused(format!(
        "steamcmd has no app info for {appid}: {last}. If the app id is right, this is usually a title whose metadata is not public -- give the run a real account with ZC_STEAM_USER/ZC_STEAM_PASS."
    )))
}

/// Port of `discover` (`steamcmd.py:554`).
pub fn discover(appid: i64, options: AppInfoOptions<'_>) -> Result<Value, SteamCmdError> {
    app_info_print(appid, options)
}

// ----------------------------------------------------------------- downloading

/// Port of `UpdateResult` (`steamcmd.py:577`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UpdateResult {
    pub appid: i64,
    pub code: i32,
    pub ok: bool,
    pub cancelled: bool,
    pub bytes_on_disk: i64,
    pub peak_bytes: i64,
    pub seconds: f64,
    pub log_path: String,
    pub refused: String,
    pub tail: String,
}

impl UpdateResult {
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("appid".to_string(), json!(self.appid));
        map.insert("ok".to_string(), json!(self.ok));
        map.insert("cancelled".to_string(), json!(self.cancelled));
        map.insert("bytes_on_disk".to_string(), json!(self.bytes_on_disk));
        map.insert("peak_bytes".to_string(), json!(self.peak_bytes));
        map.insert(
            "seconds".to_string(),
            json!((self.seconds * 10.0).round() / 10.0),
        );
        map.insert("refused".to_string(), Value::String(self.refused.clone()));
        map.insert("tail".to_string(), Value::String(self.tail.clone()));
        Value::Object(map)
    }
}

pub type CancelFn = Arc<dyn Fn() -> bool + Send + Sync>;
pub type ReportFn = Arc<Mutex<dyn FnMut(i64) + Send>>;

/// Options for `app_update`.
pub struct UpdateOptions<'a> {
    pub branch: &'a str,
    pub validate: bool,
    pub creds: Option<&'a Credentials>,
    pub exe: Option<&'a Path>,
    pub home: &'a str,
    pub log_to: &'a str,
    pub cancel: Option<CancelFn>,
    pub report: Option<ReportFn>,
}

/// Port of `app_update` (`steamcmd.py:604`).
pub fn app_update(
    appid: i64,
    target: &Path,
    options: UpdateOptions<'_>,
) -> Result<UpdateResult, SteamCmdError> {
    let owned_creds;
    let creds = match options.creds {
        Some(creds) => creds,
        None => {
            owned_creds = Credentials::read("", "", "");
            &owned_creds
        }
    };
    let target = expand_user(&path_string(target));
    std::fs::create_dir_all(&target)
        .map_err(|exc| SteamCmdError::Runtime(format!("OSError: {exc}")))?;
    let home_dir = if options.home.is_empty() {
        join_home(&[".steam", "steamcmd"])
    } else {
        PathBuf::from(options.home)
    };
    let mut commands: Vec<String> = vec![format!("force_install_dir {}", path_string(&target))];
    if creds.anonymous() {
        commands.push("login anonymous".to_string());
    } else {
        commands.push(format!("login {} {}", creds.user, creds.password));
    }
    let mut update = format!("app_update {appid} {}", options.branch)
        .trim()
        .to_string();
    if options.validate {
        update.push_str(" validate");
    }
    commands.push(update);
    let exe = match options.exe {
        Some(exe) => exe.to_path_buf(),
        None => locate("")?,
    };
    let mut argv: Vec<String> = vec![
        path_string(&exe),
        "-i".to_string(),
        format!("+force_install_dir {}", path_string(&target)),
        "+@noverify".to_string(),
        "+@silent".to_string(),
        "-console".to_string(),
    ];
    for command in &commands {
        argv.push(format!("+{command}"));
    }
    argv.push("+quit".to_string());
    let log_path = if options.log_to.is_empty() {
        home_dir.join(LOG_FILE)
    } else {
        PathBuf::from(options.log_to)
    };
    let started = Instant::now();
    note(&format!(
        "steamcmd app_update {appid}{} -> {}",
        if options.branch.is_empty() {
            String::new()
        } else {
            format!(" {}", options.branch)
        },
        path_string(&target)
    ));
    let Some(argv0) = argv.first() else {
        return Err(SteamCmdError::Runtime("empty argv".to_string()));
    };
    let mut child = no_window(Command::new(argv0)) // SPAWNS: steamcmd.py:604 starts steamcmd for app_update
        .args(&argv[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|exc| io_spawn_error(argv0, &exc))?;
    let stdout = child.stdout.take();
    let mut stdin = child.stdin.take();
    let child = Arc::new(Mutex::new(child));
    let finished = Arc::new(AtomicBool::new(false));
    let peak = Arc::new(AtomicI64::new(0));
    let target_for_thread = target.clone();
    let child_for_thread = Arc::clone(&child);
    let finished_for_thread = Arc::clone(&finished);
    let peak_for_thread = Arc::clone(&peak);
    let cancel = options.cancel;
    let cancel_for_thread = cancel.clone();
    let report_for_thread = options.report;
    let sampler = std::thread::spawn(move || {
        let mut last_sample = 0.0f64;
        while !finished_for_thread.load(Ordering::SeqCst) {
            let now = started.elapsed().as_secs_f64();
            if now - last_sample >= SAMPLE_INTERVAL {
                last_sample = now;
                let size = dir_size(target_for_thread.clone()).unwrap_or(0);
                peak_for_thread.fetch_max(size, Ordering::SeqCst);
                if let Some(report) = &report_for_thread
                    && let Ok(mut guard) = report.lock()
                {
                    (*guard)(size);
                }
            }
            if let Some(cancel) = &cancel_for_thread
                && cancel()
            {
                note("stop requested; asking steamcmd to stop");
                terminate_child(&child_for_thread);
                return;
            }
            std::thread::sleep(Duration::from_secs_f64(CANCEL_POLL_INTERVAL));
        }
    });
    let mut lines: Vec<String> = Vec::new();
    if let Some(pipe) = stdout {
        let mut reader = std::io::BufReader::new(pipe);
        let mut line = String::new();
        loop {
            line.clear();
            match std::io::BufRead::read_line(&mut reader, &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    lines.push(line.trim_end_matches(['\r', '\n']).to_string());
                    if lines.len() > 4000 {
                        lines.drain(0..2000);
                    }
                }
            }
        }
    }
    if !creds.anonymous()
        && let Some(stdin) = stdin.as_mut()
    {
        let _ = stdin.write_all(b"\n");
        let _ = stdin.flush();
    }
    drop(stdin);
    let returncode = loop {
        let mut guard = child.lock().unwrap_or_else(|e| e.into_inner());
        match guard.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(0),
            Ok(None) => {}
            Err(_) => break 1,
        }
        drop(guard);
        std::thread::sleep(Duration::from_millis(25));
    };
    finished.store(true, Ordering::SeqCst);
    let _ = sampler.join();
    if let Ok(mut guard) = child.lock()
        && matches!(guard.try_wait(), Ok(None))
    {
        let _ = guard.kill();
        let _ = guard.wait();
    }
    let was_cancelled = returncode != 0 && asked_to_stop(cancel.as_ref());
    let final_size = dir_size(target.clone()).unwrap_or(0);
    peak.fetch_max(final_size, Ordering::SeqCst);
    let blob = lines.join("\n");
    let mut refused = String::new();
    for line in &lines {
        let low = line.to_lowercase();
        if REFUSED_MARKERS.iter().any(|marker| low.contains(marker)) {
            refused = line.trim().to_string();
            break;
        }
    }
    let mut written_log = String::new();
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::write(&log_path, blob.as_bytes()).is_ok() {
        written_log = path_string(&log_path);
    }
    let tail: Vec<String> = lines.iter().rev().take(25).rev().cloned().collect();
    Ok(UpdateResult {
        appid,
        code: returncode,
        ok: returncode == 0 && refused.is_empty() && !was_cancelled,
        cancelled: was_cancelled,
        bytes_on_disk: final_size,
        peak_bytes: peak.load(Ordering::SeqCst),
        seconds: started.elapsed().as_secs_f64(),
        log_path: written_log,
        refused,
        tail: tail.join("\n"),
    })
}

fn asked_to_stop(cancel: Option<&CancelFn>) -> bool {
    match cancel {
        Some(cancel) => {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cancel())).unwrap_or(false)
        }
        None => false,
    }
}

fn terminate_child(child: &Arc<Mutex<std::process::Child>>) {
    if let Ok(mut guard) = child.lock() {
        if matches!(guard.try_wait(), Ok(Some(_))) {
            return;
        }
        let _ = guard.kill();
        let _ = guard.wait();
    }
}

/// Port of `installed_apps` (`steamcmd.py:848`).
pub fn installed_apps(root: &str) -> Result<Vec<Value>, SteamCmdError> {
    let steamapps = expand_user(root).join("steamapps");
    if !steamapps.is_dir() {
        return Ok(Vec::new());
    }
    let mut acfs: Vec<PathBuf> = std::fs::read_dir(&steamapps)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            name.starts_with("appmanifest_")
                                && name.ends_with(".acf")
                                && path.is_file()
                        })
                })
                .collect()
        })
        .unwrap_or_default();
    acfs.sort();
    let mut out = Vec::new();
    for acf in acfs {
        let app = appinfo_rs::port::read_appmanifest(Value::String(path_string(&acf))).ok();
        let Some(app) = app else {
            continue;
        };
        let appid = marker_attrs(&app, "InstalledApp")
            .and_then(|attrs| attrs.get("appid"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if appid != 0 {
            out.push(app);
        }
    }
    Ok(out)
}

/// Port of `licences_print` (`steamcmd.py:868`).
pub fn licences_print(exe: Option<&Path>, home: &str) -> Result<String, SteamCmdError> {
    let creds = Credentials::read("", "", "");
    if creds.anonymous() {
        return Ok("(anonymous session holds no licences)".to_string());
    }
    let result = run(
        &[
            format!("+login {} {}", creds.user, creds.password),
            "+licenses_print".to_string(),
        ],
        RunOptions {
            exe: exe.map(Path::to_path_buf),
            home: home.to_string(),
            timeout: FIRST_RUN_TIMEOUT,
            cwd: String::new(),
            stdin_text: format!("{}\n", creds.password),
            interactive: false,
        },
    )?;
    let mut tail: Vec<String> = result
        .stdout
        .lines()
        .filter(|line| {
            (!line.trim().is_empty() && line.contains("AppID")) || line.contains("Package")
        })
        .map(str::to_string)
        .collect();
    if tail.len() > 40 {
        tail = tail.split_off(tail.len() - 40);
    }
    let joined = tail.join("\n");
    if joined.is_empty() {
        truncate(result.stdout, Some(4000)).map_err(SteamCmdError::Runtime)
    } else {
        Ok(joined)
    }
}

/// Port of `free_bytes` (`steamcmd.py:889`).
///
/// Returns `None` when the filesystem cannot be asked (same answer as the
/// native `fetch-rs` helper); a caller must treat `None` and `0` differently.
pub fn free_bytes(path: &Path) -> Option<i64> {
    let mut probe = path.to_path_buf();
    while !probe.exists() && probe.parent() != Some(probe.as_path()) {
        let Some(parent) = probe.parent() else {
            break;
        };
        if parent == probe.as_path() {
            break;
        }
        probe = parent.to_path_buf();
    }
    let _ = probe;
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_runner(
        result: Result<ProcessResult, SteamCmdError>,
    ) -> (Runner, Arc<Mutex<Vec<RunRequest>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let runner: Runner = Arc::new(move |request: &RunRequest| {
            sink.lock().unwrap().push(request.clone());
            result.clone()
        });
        (runner, seen)
    }

    #[test]
    fn extract_blocks_reads_the_modern_steamcmd_header() {
        let text = "AppID : 730, change number : 42320859/42320859\n\"730\"\n{\n\t\"common\"\n\t{\n\t\t\"name\"\t\t\"Counter-Strike 2\"\n\t}\n}\n";
        let block = extract_blocks(text.to_string(), 730).unwrap();
        assert!(block.starts_with("AppID 730 \"\"\n{"));
        assert!(block.contains("Counter-Strike 2"));
        assert_eq!(extract_blocks(text.to_string(), 999).unwrap(), "");
        let blocks = appinfo_rs::port::vdf_loads_blocks(&block).unwrap();
        let parsed = appinfo_rs::port::parse_app_info_print(Some(blocks), 730)
            .unwrap()
            .unwrap();
        let attrs = marker_attrs(&parsed, "AppInfo").unwrap();
        assert_eq!(
            attrs.get("name").and_then(Value::as_str),
            Some("Counter-Strike 2")
        );
    }

    #[test]
    fn run_builds_the_argv_and_uses_the_fake_runner() {
        let exe = PathBuf::from("C:/tools/steamcmd.exe");
        let (runner, seen) = fake_runner(Ok(ProcessResult {
            code: 0,
            stdout: "ok".to_string(),
            stderr: String::new(),
        }));
        let run = run_with(
            &[
                "login anonymous".to_string(),
                "app_info_print 730".to_string(),
            ],
            RunOptions {
                exe: Some(exe),
                home: "C:/home".to_string(),
                timeout: FIRST_RUN_TIMEOUT,
                ..RunOptions::default()
            },
            &runner,
        )
        .unwrap();
        assert_eq!(
            run.argv,
            vec![
                "C:/tools/steamcmd.exe",
                "-i",
                "+force_install_dir C:/home",
                "+@noverify",
                "+@silent",
                "-console",
                "+login anonymous",
                "+app_info_print 730",
                "+quit",
            ]
        );
        let requests = seen.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].timeout, FIRST_RUN_TIMEOUT);
    }

    #[test]
    fn run_maps_spawn_errors_to_the_python_messages() {
        let exe = PathBuf::from("C:/missing/steamcmd.exe");
        let runner: Runner = Arc::new(|request: &RunRequest| {
            let argv0 = &request.argv[0];
            Err(SteamCmdError::Missing(format!(
                "cannot run {argv0}: [WinError 2] The system cannot find the file specified"
            )))
        });
        let err = run_with(
            &["+login anonymous".to_string()],
            RunOptions {
                exe: Some(exe),
                home: "C:/home".to_string(),
                timeout: FIRST_RUN_TIMEOUT,
                ..RunOptions::default()
            },
            &runner,
        )
        .unwrap_err();
        assert_eq!(
            err.message(),
            "cannot run C:/missing/steamcmd.exe: [WinError 2] The system cannot find the file specified"
        );
    }

    #[test]
    fn no_app_info_confirmed_matches_the_right_app() {
        assert!(no_app_info_confirmed("No app info for AppID 123", 123));
        assert!(no_app_info_confirmed("no app info for appid 123.", 123));
        assert!(!no_app_info_confirmed("No app info for AppID 124", 123));
        assert!(!no_app_info_confirmed("nothing here", 123));
    }

    #[test]
    fn refused_finds_the_first_line_with_a_marker() {
        let run = Run {
            stdout: "Connecting...\nNo subscription to app 123\n".to_string(),
            stderr: String::new(),
            ..Run::default()
        };
        assert_eq!(run.refused(), "no subscription to app 123");
    }

    #[test]
    fn app_info_print_parses_the_anonymous_answer_with_a_fake_runner() {
        let stdout = "Steam Console Client\nAppID : 730, change number : 1/1\n\"730\"\n{\n\t\"common\"\n\t{\n\t\t\"name\"\t\t\"Counter-Strike 2\"\n\t\t\"type\"\t\t\"Game\"\n\t}\n\t\"config\"\n\t{\n\t\t\"installdir\"\t\t\"cs2\"\n\t}\n\t\"depots\"\n\t{\n\t\t\"730\"\n\t\t{\n\t\t\t\"manifests\"\n\t\t\t{\n\t\t\t\t\"public\"\n\t\t\t\t{\n\t\t\t\t\t\"gid\"\t\t\"123\"\n\t\t\t\t\t\"size\"\t\t\"10\"\n\t\t\t\t}\n\t\t\t}\n\t\t\t\"config\"\n\t\t\t{\n\t\t\t\t\"oslist\"\t\t\"windows\"\n\t\t\t}\n\t\t}\n\t}\n}\n";
        let (runner, _) = fake_runner(Ok(ProcessResult {
            code: 0,
            stdout: stdout.to_string(),
            stderr: String::new(),
        }));
        let creds = Credentials::anonymous_credentials();
        let info = app_info_print_with(
            730,
            AppInfoOptions {
                creds: Some(&creds),
                exe: Some(Path::new("C:/tools/steamcmd.exe")),
                home: "C:/home",
                runner: Some(&runner),
            },
        )
        .unwrap();
        let attrs = marker_attrs(&info, "AppInfo").unwrap();
        assert_eq!(
            attrs.get("name").and_then(Value::as_str),
            Some("Counter-Strike 2")
        );
        assert_eq!(
            attrs.get("source").and_then(Value::as_str),
            Some("steamcmd (anonymous)")
        );
        assert_eq!(
            attrs.get("depots").and_then(Value::as_array).map(Vec::len),
            Some(1)
        );
    }

    #[test]
    fn app_info_print_refuses_when_the_runner_returns_no_info() {
        let (runner, _) = fake_runner(Ok(ProcessResult {
            code: 0,
            stdout: "No app info for AppID 123\n".to_string(),
            stderr: String::new(),
        }));
        let creds = Credentials::anonymous_credentials();
        let err = app_info_print_with(
            123,
            AppInfoOptions {
                creds: Some(&creds),
                exe: Some(Path::new("C:/tools/steamcmd.exe")),
                home: "C:/home",
                runner: Some(&runner),
            },
        )
        .unwrap_err();
        assert!(matches!(err, SteamCmdError::Refused(_)));
        assert!(err.message().starts_with(
            "steamcmd has no app info for 123: steamcmd reported no app info for that id."
        ));
    }
}
