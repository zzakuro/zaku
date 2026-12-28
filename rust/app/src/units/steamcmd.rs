//! Glue for `zaku app` and `zaku licenses`: the plans, guards and the SteamCMD
//! invocations are native.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use clap::ArgMatches;
use serde_json::{Map, Value};

use super::appinfo::{
    AppInfoView, arg_error, credentials, effective_home, help_for, human, load_appinfo, logged_in,
    resolve_appid,
};
use super::common::{
    banner, error, expand_user, home_dir, join_path, norm_path, note, out_text, py_json, rule, warn,
};
use steamcmd_rs::port::{SteamCmdError, UpdateOptions};

const MIN_FREE_BYTES: i64 = 2 << 30;

fn take_value<'a, I: Iterator<Item = &'a OsString>>(
    iter: &mut I,
    inline: Option<String>,
) -> Option<String> {
    if let Some(v) = inline {
        return Some(v);
    }
    iter.next().map(|v| v.to_string_lossy().to_string())
}

fn guard_root(root: &str, allow: bool) -> Option<ExitCode> {
    if allow {
        return None;
    }
    let path = Path::new(root);
    let (dest, library) = crate::web::state::guard_destination(path, "download")?;
    let dest_text = norm_path(dest);
    let lib_text = norm_path(&library.to_string_lossy());
    error(&format!(
        "{dest_text} is inside the Steam library at {lib_text}. This tool writes downloads, not installs, and putting one there makes Steam's view of the library and the disk disagree. Point --out somewhere else -- a plain empty directory is fine. If you know the existing library is not managed by Steam and you want the game beside it anyway, pass --allow-in-steam-library; nothing is written inside steamapps/ either way."
    ));
    Some(ExitCode::from(1))
}

fn free_space_check(dest: &str, needed: i64, quiet: bool) -> Result<(), String> {
    if needed <= 0 {
        return Ok(());
    }
    let free = steamcmd_rs::port::free_bytes(Path::new(dest));
    let Some(free) = free else {
        warn("could not read free space; going ahead anyway");
        return Ok(());
    };
    if free < needed.max(MIN_FREE_BYTES) {
        return Err(format!(
            "{dest} has {} free and this wants about {}. Free some up, or point --out somewhere with room.",
            human(free),
            human(needed)
        ));
    }
    note(
        quiet,
        &format!(
            "{} free at {dest}, needing about {}",
            human(free),
            human(needed)
        ),
    );
    Ok(())
}

struct AppArgs<'a> {
    app: &'a str,
    folder: &'a str,
    out: &'a str,
    branch: &'a str,
    user: &'a str,
    pass: Option<&'a str>,
    steamcmd_exe: &'a str,
    steam_home: &'a str,
    validate: bool,
    allow_in_steam_library: bool,
    quiet: bool,
    dry_run: bool,
    want_json: bool,
}

fn run_app(args: &AppArgs) -> ExitCode {
    let Some(home) = home_dir() else {
        error("cannot determine the home directory");
        return ExitCode::from(1);
    };
    let root_raw = if args.out.is_empty() {
        join_path(&home, "zakuro-depots")
    } else {
        norm_path(&expand_user(args.out))
    };
    if let Some(code) = guard_root(&root_raw, args.allow_in_steam_library) {
        return code;
    }
    let creds = credentials(args.user, args.pass);
    banner(args.quiet);
    logged_in(&creds, args.quiet);
    rule(args.quiet, "resolving");
    let query = args.app.trim();
    if query.is_empty() && args.folder.is_empty() {
        error(
            "cannot work out which app '' is. Pass a numeric app id, or --folder with a directory the game is in.",
        );
        return ExitCode::from(1);
    }
    let (appid, name) = match resolve_appid(query, args.folder, args.quiet) {
        Ok(found) => found,
        Err(message) => {
            error(&message);
            return ExitCode::from(1);
        }
    };

    rule(args.quiet, "app info");
    let info_value = match load_appinfo(
        appid,
        args.steamcmd_exe,
        args.steam_home,
        &creds,
        args.quiet,
    ) {
        Ok(value) => Some(value),
        Err(message) => {
            if !message.is_empty() {
                note(args.quiet, &message);
            }
            warn("no app info; going straight to app_update");
            None
        }
    };
    let info = info_value.as_ref().and_then(AppInfoView::from_value);
    let installdir = info
        .as_ref()
        .map(|i| i.installdir.clone())
        .unwrap_or_default();
    let display_name = info
        .as_ref()
        .map(|i| i.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| name.clone());
    let folder_name = match appinfo_rs::port::destination(
        Value::String(root_raw.clone()),
        appid,
        installdir,
        display_name.clone(),
    ) {
        Ok(Value::String(folder)) => folder,
        _ => format!("app_{appid}"),
    };
    let dest = join_path(&root_raw, &folder_name);
    if let Some(info) = info.as_ref()
        && let Err(message) = free_space_check(&dest, info.total_size(None), args.quiet)
    {
        error(&message);
        return ExitCode::from(1);
    }
    if args.want_json {
        let mut plan = Map::new();
        plan.insert("appid".to_string(), Value::from(appid));
        plan.insert("dest".to_string(), Value::String(dest.clone()));
        plan.insert("branch".to_string(), Value::String(args.branch.to_string()));
        plan.insert("name".to_string(), Value::String(display_name));
        let mut doc = Map::new();
        doc.insert("plan".to_string(), Value::Object(plan));
        let mut text = String::new();
        py_json(&Value::Object(doc), 2, 0, &mut text);
        out_text(&text);
    }
    if args.dry_run {
        note(args.quiet, "--dry-run: stopping before the download");
        return ExitCode::SUCCESS;
    }
    rule(args.quiet, "downloading");
    let exe_path = if args.steamcmd_exe.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(expand_user(args.steamcmd_exe)))
    };
    let home_dir = effective_home(args.steam_home);
    let log_to = join_path(&join_path(&root_raw, "logs"), &format!("app-{appid}.log"));
    let result = match steamcmd_rs::port::app_update(
        appid,
        Path::new(&dest),
        UpdateOptions {
            branch: args.branch,
            validate: args.validate,
            creds: Some(&creds),
            exe: exe_path.as_deref(),
            home: &home_dir,
            log_to: &log_to,
            cancel: None,
            report: None,
        },
    ) {
        Ok(result) => result,
        Err(SteamCmdError::Missing(message) | SteamCmdError::Refused(message))
        | Err(SteamCmdError::Value(message))
        | Err(SteamCmdError::Runtime(message)) => {
            error(&message);
            return ExitCode::from(1);
        }
    };
    if !result.ok {
        if !result.refused.is_empty() {
            error(&format!("steamcmd refused: {}", result.refused));
        } else {
            error(&format!("steamcmd exited {}", result.code));
        }
        if !result.log_path.is_empty() {
            note(args.quiet, &format!("  full output: {}", result.log_path));
        }
        let tail_lines: Vec<&str> = result.tail.lines().collect();
        let start = tail_lines.len().saturating_sub(8);
        for line in &tail_lines[start..] {
            note(args.quiet, &format!("  {line}"));
        }
        if args.want_json {
            let mut text = String::new();
            py_json(&result.to_value(), 2, 0, &mut text);
            out_text(&text);
        }
        return ExitCode::from(1);
    }
    note(
        args.quiet,
        &format!("done: {} in {dest}", human(result.bytes_on_disk)),
    );
    if args.want_json {
        let mut text = String::new();
        py_json(&result.to_value(), 2, 0, &mut text);
        out_text(&text);
    }
    ExitCode::SUCCESS
}

pub fn run(command: &str, matches: &ArgMatches) -> ExitCode {
    let mut app = String::new();
    let mut folder = String::new();
    let mut user = String::new();
    let mut pass: Option<String> = None;
    let mut out = String::new();
    let mut branch = String::new();
    let mut steamcmd_exe = String::new();
    let mut steam_home = String::new();
    let mut validate = false;
    let mut allow_in_steam_library = false;
    let mut dry_run = false;
    let mut quiet = false;
    let mut want_json = false;

    let mut iter = matches.get_many::<OsString>("args").into_iter().flatten();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        if text == "-h" || text == "--help" {
            return help_for(command);
        }
        if text.starts_with('-') {
            let name = text.split('=').next().unwrap_or("");
            let inline = text.split_once('=').map(|(_, v)| v.to_string());
            match name {
                "--quiet" => quiet = true,
                "--json" => want_json = true,
                "--validate" => validate = true,
                "--include-shared" => {}
                "--allow-in-steam-library" => allow_in_steam_library = true,
                "--dry-run" => dry_run = true,
                "--folder" => {
                    let Some(v) = take_value(&mut iter, inline.clone()) else {
                        return arg_error(command, "argument --folder: expected one argument");
                    };
                    folder = v;
                }
                "--out" => {
                    let Some(v) = take_value(&mut iter, inline.clone()) else {
                        return arg_error(command, "argument --out: expected one argument");
                    };
                    out = v;
                }
                "--branch" => {
                    let Some(v) = take_value(&mut iter, inline.clone()) else {
                        return arg_error(command, "argument --branch: expected one argument");
                    };
                    branch = v;
                }
                "--steamcmd" => {
                    let Some(v) = take_value(&mut iter, inline.clone()) else {
                        return arg_error(command, "argument --steamcmd: expected one argument");
                    };
                    steamcmd_exe = v;
                }
                "--steam-user" => {
                    let Some(v) = take_value(&mut iter, inline.clone()) else {
                        return arg_error(command, "argument --steam-user: expected one argument");
                    };
                    user = v;
                }
                "--steam-pass" => {
                    let Some(v) = take_value(&mut iter, inline.clone()) else {
                        return arg_error(command, "argument --steam-pass: expected one argument");
                    };
                    pass = Some(v);
                }
                "--steam-home" => {
                    let Some(v) = take_value(&mut iter, inline.clone()) else {
                        return arg_error(command, "argument --steam-home: expected one argument");
                    };
                    steam_home = v;
                }
                "--max-running" => {
                    let Some(v) = take_value(&mut iter, inline.clone()) else {
                        return arg_error(command, "argument --max-running: expected one argument");
                    };
                    if v.trim().parse::<i64>().is_err() {
                        return arg_error(
                            command,
                            &format!("argument --max-running: invalid int value: '{v}'"),
                        );
                    }
                }
                "--depotdownloader" => {
                    if take_value(&mut iter, inline.clone()).is_none() {
                        return arg_error(
                            command,
                            &format!("argument {name}: expected one argument"),
                        );
                    }
                }
                _ => {
                    return arg_error(command, &format!("unrecognized arguments: {text}"));
                }
            }
            continue;
        }
        if app.is_empty() {
            app = text;
        } else if command == "app" {
            return arg_error(command, &format!("unrecognized arguments: {text}"));
        }
    }

    match command {
        "app" => run_app(&AppArgs {
            app: &app,
            folder: &folder,
            out: &out,
            branch: &branch,
            user: &user,
            pass: pass.as_deref(),
            steamcmd_exe: &steamcmd_exe,
            steam_home: &steam_home,
            validate,
            allow_in_steam_library,
            quiet,
            dry_run,
            want_json,
        }),
        "licenses" => {
            let creds = credentials(&user, pass.as_deref());
            banner(quiet);
            logged_in(&creds, quiet);
            rule(quiet, "reading licences");
            if creds.anonymous() {
                warn(
                    "running anonymously, so there are no licences to read. Set ZC_STEAM_USER and ZC_STEAM_PASS to see them.",
                );
                if want_json {
                    let mut doc = Map::new();
                    doc.insert("anonymous".to_string(), Value::Bool(true));
                    doc.insert("licenses".to_string(), Value::String(String::new()));
                    let mut text = String::new();
                    py_json(&Value::Object(doc), 2, 0, &mut text);
                    out_text(&text);
                }
                return ExitCode::from(1);
            }
            let home = effective_home(&steam_home);
            let _ = steamcmd_exe;
            let text = match steamcmd_rs::port::licences_print(None, &home) {
                Ok(text) => text,
                Err(SteamCmdError::Missing(message) | SteamCmdError::Refused(message))
                | Err(SteamCmdError::Value(message))
                | Err(SteamCmdError::Runtime(message)) => {
                    error(&message);
                    return ExitCode::from(1);
                }
            };
            for line in text.lines() {
                note(quiet, line);
            }
            if want_json {
                let mut doc = Map::new();
                doc.insert("anonymous".to_string(), Value::Bool(false));
                doc.insert("licenses".to_string(), Value::String(text));
                let mut out_text_buf = String::new();
                py_json(&Value::Object(doc), 2, 0, &mut out_text_buf);
                out_text(&out_text_buf);
            }
            ExitCode::SUCCESS
        }
        _ => ExitCode::from(2),
    }
}
