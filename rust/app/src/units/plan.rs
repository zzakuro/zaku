//! Glue for `zaku plan`: what `get` would do, stopped before the CDN.

use std::process::ExitCode;

use clap::ArgMatches;
use serde_json::Value;

use super::common::{banner, error, note, out_text, py_json, py_repr, rule};
use super::fetch::{Parsed, appids_from, options_from, parse_common};
use crate::engine::Host;

/// `describe_plan`: one line per depot, from a `plan.to_dict()`.
fn describe_plan(plan: &Value, quiet: bool) {
    let Some(rows) = plan.get("depots").and_then(Value::as_array) else {
        return;
    };
    for row in rows {
        let depot = row.get("depot").and_then(Value::as_i64).unwrap_or(0);
        let role = row.get("role").and_then(Value::as_str).unwrap_or("");
        let mut bits: Vec<String> = vec![format!("depot {depot} {role}")];
        let manifest = row.get("manifest").and_then(Value::as_i64).unwrap_or(0);
        bits.push(if manifest != 0 {
            format!("manifest {manifest}")
        } else {
            "no manifest".to_string()
        });
        bits.push(
            row.get("reason")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
        if row
            .get("superseded")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            bits.push("(superseded)".to_string());
        }
        let skipped = row.get("skipped").and_then(Value::as_bool).unwrap_or(false);
        let key_state = row.get("key_state").and_then(Value::as_str).unwrap_or("");
        let key_origin = row.get("key_origin").and_then(Value::as_str).unwrap_or("");
        if skipped {
            bits.push(format!(
                "skipped: {}",
                row.get("skipped_reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
            ));
        } else if key_state == "ok" {
            bits.push(format!("key from {key_origin}"));
        } else if key_state == "suspect" {
            bits.push(format!("key from {key_origin} is suspect"));
        } else {
            bits.push("NO KEY".to_string());
        }
        let size = row.get("size_on_disk").and_then(Value::as_i64).unwrap_or(0);
        if size != 0 {
            bits.push(fetch_rs::port::human(size).unwrap_or_default());
        }
        note(quiet, &format!("  {}", bits.join("  ")));
    }
}

fn show_plan(appid: i64, payload: &Value, quiet: bool) {
    if payload.get("kind").and_then(Value::as_str) != Some("plan") {
        return;
    }
    let Some(plan) = payload.get("plan") else {
        return;
    };
    let name = plan.get("name").and_then(Value::as_str).unwrap_or("");
    let installdir = plan.get("installdir").and_then(Value::as_str).unwrap_or("");
    let target = if installdir.is_empty() {
        "(no installdir)"
    } else {
        installdir
    };
    note(quiet, &format!("app {appid} {} -> {target}", py_repr(name)));
    describe_plan(plan, quiet);
    if let Some(source) = plan.get("source").and_then(Value::as_str)
        && !source.is_empty()
    {
        note(quiet, &format!("from {source}"));
    }
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let a = match parse_common("plan", matches, &[], &[]) {
        Parsed::Args(a) => *a,
        Parsed::Exit(code) => return code,
    };
    let quiet = a.quiet;
    banner(quiet);
    let appids = appids_from(&a.positional, quiet);
    if appids.is_empty() {
        error("no app id given");
        return ExitCode::from(1);
    }
    let mut options = options_from(&a);
    options.dry_run = true;
    let want_json = a.want_json;
    fetch_rs::port::set_quiet(quiet);

    if want_json {
        let mut host = Host::new().with_cli(quiet, "", "", &a.username, &a.password);
        let mut emit = |payload: Value| {
            let mut text = String::new();
            py_json(&payload, 2, 0, &mut text);
            out_text(&text);
        };
        let mut emit_opt: Option<&mut dyn FnMut(Value)> = Some(&mut emit);
        let _ = fetch_rs::port::run(&appids, &options, &mut host, &mut emit_opt, None);
        return ExitCode::SUCCESS;
    }

    let mut host = Host::new().with_cli(quiet, "", "", &a.username, &a.password);
    for appid in appids {
        rule(quiet, &format!("app {appid}"));
        let mut show = |payload: Value| show_plan(appid, &payload, quiet);
        let mut show_opt: Option<&mut dyn FnMut(Value)> = Some(&mut show);
        let outcome = fetch_rs::port::run_one(appid, &options, &mut host, &mut show_opt, None);
        if !outcome.note.is_empty() {
            note(quiet, &outcome.note);
        }
    }
    ExitCode::SUCCESS
}
