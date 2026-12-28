mod cli;
mod engine;
mod help_text;
mod units;
mod web;

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

const LINE_END: &str = if cfg!(windows) { "\r\n" } else { "\n" };
const TUI_GONE: &str = "the terminal UI was removed; use `zaku web` for the browser UI";
const FALLBACK_LOG: &str = "RUST_ANYTHING_FALLBACK_LOG";
const COMMANDS: [&str; 35] = [
    "info",
    "search",
    "probe",
    "owned",
    "harvest",
    "licenses",
    "depots",
    "app",
    "verify",
    "batch",
    "describe",
    "luatools",
    "get",
    "getraw",
    "plan",
    "auto",
    "provider",
    "entitlement",
    "fixes",
    "auth",
    "fixapply",
    "onlinefix",
    "csrin",
    "download",
    "tools",
    "library",
    "config",
    "upload",
    "archive",
    "web",
    "tui",
    "scan",
    "fix",
    "crack",
    "autopatch",
];

fn out_text(text: &str) {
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

/// Tells `rust-anything app replay` this build counts its fallbacks, even when it makes none.
fn report_fallbacks() {
    if let Some(path) = std::env::var_os(FALLBACK_LOG) {
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path);
    }
}

fn root_error_line(text: &str) {
    let mut out = std::io::stderr().lock();
    let body = text.replace("\r\n", "\n").replace('\n', LINE_END);
    let _ = out.write_all(body.as_bytes());
    let _ = out.write_all(LINE_END.as_bytes());
    let _ = out.flush();
}

fn root_top_usage() -> &'static str {
    help_text::TOP
        .split("\n\n")
        .next()
        .unwrap_or(help_text::TOP)
        .trim_end()
}

fn py_repr_text(text: &str) -> String {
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

fn root_error(message: &str) -> ExitCode {
    root_error_line(&format!("{}\nzaku: error: {message}", root_top_usage()));
    ExitCode::from(2)
}

fn root_unrecognized(tokens: &[String]) -> ExitCode {
    root_error(&format!("unrecognized arguments: {}", tokens.join(" ")))
}

fn invalid_command(command: &str) -> ExitCode {
    root_error(&format!(
        "argument COMMAND: invalid choice: {} (choose from {})",
        py_repr_text(command),
        COMMANDS.join(", ")
    ))
}

type ConfigMap = Vec<(&'static str, serde_json::Value)>;

fn truthy(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(flag) => *flag,
        serde_json::Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        serde_json::Value::String(text) => !text.is_empty(),
        serde_json::Value::Array(items) => !items.is_empty(),
        serde_json::Value::Object(map) => !map.is_empty(),
    }
}

/// `load_config`: the config file's path and its flattened defaults.
/// The path is `--config`, then `ZAKURO_CONFIG`, then the platform config home,
/// then `./config.json`. Errors stop the run before any command starts.
fn load_config(tokens: &[String]) -> Result<(Vec<String>, Option<String>, ConfigMap), ExitCode> {
    let mut rest: Vec<String> = Vec::new();
    let mut path = String::new();
    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        if token == "--config" {
            let Some(value) = tokens.get(index + 1) else {
                return Err(root_error("argument --config: expected one argument"));
            };
            path = value.clone();
            index += 2;
            continue;
        }
        if let Some(value) = token.strip_prefix("--config=") {
            path = value.to_string();
            index += 1;
            continue;
        }
        rest.push(token.clone());
        index += 1;
    }
    let mut found: Option<String> = None;
    if !path.is_empty() {
        found = Some(path);
    } else {
        let named = std::env::var("ZAKURO_CONFIG").unwrap_or_default();
        let named = named.trim();
        if !named.is_empty() {
            found = Some(named.to_string());
        }
    }
    if found.is_none() {
        let platform = units::config_file();
        if std::path::Path::new(&platform).is_file() {
            found = Some(platform);
        }
    }
    if found.is_none()
        && let Ok(cwd) = std::env::current_dir()
    {
        let local = cwd.join("config.json");
        if local.is_file() {
            found = Some(local.to_string_lossy().into_owned());
        }
    }
    let Some(path) = found else {
        return Ok((rest, None, Vec::new()));
    };
    let read_path = units::expand_user(&path);
    let text = match std::fs::read_to_string(&read_path) {
        Err(error) => {
            let errno = error.raw_os_error().unwrap_or(0);
            let message = match errno {
                2 => "No such file or directory".to_string(),
                13 => "Permission denied".to_string(),
                21 => "Is a directory".to_string(),
                _ => error.to_string(),
            };
            let native = units::norm_path(&read_path);
            root_error_line(&format!(
                "cannot read config {path}: [Errno {errno}] {message}: {}",
                py_repr_text(&native)
            ));
            return Err(ExitCode::from(1));
        }
        Ok(text) => text,
    };
    let raw = match serde_json::from_str::<serde_json::Value>(&text) {
        Err(error) => {
            root_error_line(&format!("{path} is not valid JSON: {error}"));
            return Err(ExitCode::from(1));
        }
        Ok(serde_json::Value::Object(map)) => map,
        Ok(other) => {
            let kind = match other {
                serde_json::Value::Array(_) => "list",
                serde_json::Value::String(_) => "str",
                serde_json::Value::Bool(_) => "bool",
                serde_json::Value::Number(_) => {
                    if other.is_i64() || other.is_u64() {
                        "int"
                    } else {
                        "float"
                    }
                }
                _ => "NoneType",
            };
            root_error_line(&format!("{path} must hold a JSON object, not {kind}"));
            return Err(ExitCode::from(1));
        }
    };
    let mut defaults: ConfigMap = Vec::new();
    if let Some(root) = raw.get("root")
        && truthy(root)
    {
        defaults.push(("out", root.clone()));
    }
    let pairs = [
        ("steam", "steamcmd", "steamcmd"),
        ("steam", "home", "steam_home"),
        ("depotdownloader", "path", "depotdownloader"),
        ("library", "path", "library"),
        ("defaults", "branch", "branch"),
        ("defaults", "include_shared", "include_shared"),
        ("defaults", "validate", "validate"),
        ("defaults", "max_threads", "max_threads"),
        ("defaults", "max_running", "max_running"),
        ("defaults", "manifest_source", "manifest_source"),
    ];
    for (group, key, dest) in pairs {
        let value = raw
            .get(group)
            .and_then(|section| section.as_object())
            .and_then(|section| section.get(key));
        if let Some(value) = value
            && !value.is_null()
            && !(value.is_string() && value.as_str() == Some(""))
        {
            defaults.push((dest, value.clone()));
        }
    }
    Ok((rest, Some(path), defaults))
}

/// The flag and kind for each config destination.
fn dest_flag(dest: &str) -> Option<(&'static str, bool)> {
    Some(match dest {
        "out" => ("--out", false),
        "branch" => ("--branch", false),
        "include_shared" => ("--include-shared", true),
        "validate" => ("--validate", true),
        "steamcmd" => ("--steamcmd", false),
        "depotdownloader" => ("--depotdownloader", false),
        "steam_home" => ("--steam-home", false),
        "max_running" => ("--max-running", false),
        "library" => ("--library", false),
        "max_threads" => ("--max-threads", false),
        "manifest_source" => ("--manifest-source", false),
        _ => return None,
    })
}

/// The destinations each subcommand's parser knows, from `build_parser` in
/// `zakuro_cli.py`. A config key only reaches a command whose parser declares it.
fn config_dests(command: &str) -> &'static [&'static str] {
    const COMMON_AUTH: &[&str] = &[
        "out",
        "branch",
        "include_shared",
        "validate",
        "steamcmd",
        "depotdownloader",
        "steam_home",
        "max_running",
    ];
    match command {
        "info" | "app" | "verify" => COMMON_AUTH,
        "depots" | "batch" => &[
            "out",
            "branch",
            "include_shared",
            "validate",
            "steamcmd",
            "depotdownloader",
            "steam_home",
            "max_running",
            "max_threads",
        ],
        "search" | "probe" | "describe" | "entitlement" | "csrin" | "download" | "tools" => {
            &["max_running"]
        }
        "owned" | "harvest" => &["library", "max_running"],
        "licenses" => &["steamcmd", "depotdownloader", "steam_home", "max_running"],
        "luatools" => &[
            "steamcmd",
            "depotdownloader",
            "steam_home",
            "max_running",
            "manifest_source",
            "out",
            "branch",
            "validate",
            "max_threads",
        ],
        "get" | "getraw" | "plan" | "auto" => &[
            "manifest_source",
            "out",
            "branch",
            "library",
            "depotdownloader",
            "max_threads",
        ],
        "provider" => &["max_running", "manifest_source"],
        "fixes" => &["steamcmd", "depotdownloader", "steam_home"],
        "upload" | "archive" => &["max_running"],
        "web" | "tui" => &["max_running", "out"],
        _ => &[],
    }
}

fn has_flag(user: &[String], flag: &str) -> bool {
    for token in user {
        if token == "--" {
            break;
        }
        if token == flag || token.starts_with(&format!("{flag}=")) {
            return true;
        }
    }
    false
}

/// Prepends the config defaults as flags for the options the user did not give.
fn inject_defaults(command: &str, defaults: &ConfigMap, user: &[String]) -> Vec<String> {
    let dests = config_dests(command);
    let mut flags: Vec<String> = Vec::new();
    for (dest, value) in defaults {
        if !dests.contains(dest) {
            continue;
        }
        let Some((flag, is_bool)) = dest_flag(dest) else {
            continue;
        };
        if has_flag(user, flag) {
            continue;
        }
        if is_bool {
            if truthy(value) {
                flags.push(flag.to_string());
            }
            continue;
        }
        let text = match value {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Number(number) => number.to_string(),
            serde_json::Value::Bool(flag_value) => flag_value.to_string(),
            _ => continue,
        };
        flags.push(flag.to_string());
        flags.push(text);
    }
    flags
}

fn wants_help(args: &[String]) -> bool {
    args.iter().any(|token| token == "-h" || token == "--help")
}

/// Help, version and the bare invocation, answered directly.
fn early(args: &[String]) -> Option<ExitCode> {
    match args.first().map(String::as_str) {
        None => {
            out_text(help_text::TOP);
            Some(ExitCode::from(2))
        }
        Some("--help") | Some("-h") => {
            out_text(help_text::TOP);
            Some(ExitCode::SUCCESS)
        }
        Some("--version") => {
            out_text("zaku 0.1.0");
            Some(ExitCode::SUCCESS)
        }
        Some(command) if args.len() == 2 && (args[1] == "--help" || args[1] == "-h") => {
            let text = help_text::subcommand(command)?;
            out_text(&text);
            Some(ExitCode::SUCCESS)
        }
        _ => None,
    }
}

/// Root-level failures the subcommand parsers never see: an unknown command, an unknown option,
/// or missing values for the options only the root accepts.
fn root_failure(args: &[String]) -> ExitCode {
    let mut index = 0;
    while index < args.len() {
        let token = &args[index];
        if token == "-h" || token == "--help" {
            out_text(help_text::TOP);
            return ExitCode::SUCCESS;
        }
        if token == "--version" {
            out_text("zaku 0.1.0");
            return ExitCode::SUCCESS;
        }
        if token.starts_with('-') && token != "-" {
            index += 1;
            continue;
        }
        return if COMMANDS.contains(&token.as_str()) {
            root_unrecognized(&args[index..].iter().skip(1).cloned().collect::<Vec<_>>())
        } else {
            invalid_command(token)
        };
    }
    root_unrecognized(args)
}

fn main() -> ExitCode {
    report_fallbacks();
    let argv: Vec<OsString> = std::env::args_os().collect();
    let mode_old = std::env::var_os("RUST_ANYTHING_MODE").is_some_and(|mode| mode == "old");
    // `zaku web` carries its own flags (--host, --port, --token, --out,
    // --max-running), which the front-door parser leaves to the command itself.
    if !mode_old && argv.get(1).is_some_and(|arg| arg == "web") {
        return web::main(&argv[2..]);
    }
    let raw: Vec<String> = argv
        .iter()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let (rest, _config_path, defaults) = match load_config(&raw) {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    let command = rest.first().cloned().unwrap_or_default();
    let args = if wants_help(&rest) || rest.is_empty() {
        rest
    } else {
        let flags = inject_defaults(&command, &defaults, &rest);
        let mut combined = vec![command.clone()];
        combined.extend(flags);
        combined.extend(rest[1..].iter().cloned());
        combined
    };
    if !mode_old && let Some(code) = early(&args) {
        return code;
    }
    if !mode_old && command == "web" {
        let web_args: Vec<OsString> = args[1..].iter().map(OsString::from).collect();
        return web::main(&web_args);
    }
    // The terminal UI is not ported: `tui` is a refusal stub that keeps the
    // recorded `--help` text (handled above) and exits 2 for every run.
    if !mode_old && args.first().is_some_and(|arg| arg == "tui") {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(TUI_GONE.as_bytes());
        let _ = err.write_all(LINE_END.as_bytes());
        let _ = err.flush();
        return ExitCode::from(2);
    }
    if !mode_old {
        let cli_args: Vec<OsString> = std::iter::once("zaku".to_string())
            .chain(args.iter().cloned())
            .map(OsString::from)
            .collect();
        match cli::command().try_get_matches_from(&cli_args) {
            Ok(matches) => {
                let (command, sub) = matches.subcommand().unwrap_or((cli::ROOT, &matches));
                if command == cli::ROOT {
                    return root_failure(&args);
                }
                if let Some(code) = units::dispatch(command, sub) {
                    return code;
                }
                return root_failure(&args);
            }
            Err(_) => return root_failure(&args),
        }
    }
    root_failure(&args)
}
