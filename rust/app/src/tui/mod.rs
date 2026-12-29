//! `zaku tui`: a terminal front end over the same `Server` and job queue the
//! browser page drives. Port of `zaku_tui.py`.

mod term;

use std::collections::HashMap;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::web::data::{FIX_SOURCES, split_targets};
use crate::web::http::{fixes_lookup, ryuu_request_answer, test_credential};
use crate::web::jobs::Job;
use crate::web::state::Server;
use term::{MIN_H, MIN_W, RESET, Terminal};

// ---------------------------------------------------------------- the palette

const GRADIENT: [(u8, u8, u8); 7] = [
    (255, 99, 132),
    (255, 159, 90),
    (255, 214, 102),
    (150, 235, 120),
    (90, 220, 200),
    (100, 170, 255),
    (180, 130, 255),
];
const STOPS: usize = GRADIENT.len();
const INTRO_SECONDS: f64 = 0.45;
const COMPACT_W: usize = 52;
const COMPACT_H: usize = 14;
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const WORDMARK: &str = "ZAKU";
const VIEWS: [&str; 4] = ["sources", "fixes", "runs", "creds"];

fn stage_ms(stage: &str) -> u64 {
    match stage {
        "sources" | "actions" | "options" => 50,
        "run" => 33,
        "done" => 80,
        "fixes" => 80,
        "runs" | "creds" => 100,
        _ => 50,
    }
}

const BANNER: [(char, [&str; 5]); 4] = [
    ('Z', ["█████", "   ██", "  ██ ", " ██  ", "█████"]),
    ('A', [" ███ ", "█   █", "█████", "█   █", "█   █"]),
    ('K', ["█   █", "█  █ ", "███  ", "█  █ ", "█   █"]),
    ('U', ["█   █", "█   █", "█   █", "█   █", " ███ "]),
];

fn banner_lines() -> Vec<String> {
    (0..5)
        .map(|index| {
            WORDMARK
                .chars()
                .filter_map(|ch| BANNER.iter().find(|(c, _)| *c == ch))
                .map(|(_, rows)| rows[index])
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

// ------------------------------------------------------------------- geometry

fn ease_out_cubic(t: f64) -> f64 {
    let clamped = t.clamp(0.0, 1.0);
    1.0 - (1.0 - clamped).powi(3)
}

fn py_round(value: f64) -> i64 {
    value.round_ties_even() as i64
}

fn mix(a: (u8, u8, u8), b: (u8, u8, u8), t: f64) -> (u8, u8, u8) {
    let share = t.clamp(0.0, 1.0);
    let blend = |x: u8, y: u8| -> u8 {
        let value = x as f64 + (y as f64 - x as f64) * share;
        py_round(value).clamp(0, 255) as u8
    };
    (blend(a.0, b.0), blend(a.1, b.1), blend(a.2, b.2))
}

fn ramp_at(position: f64) -> (u8, u8, u8) {
    let point = position.rem_euclid(1.0) * STOPS as f64;
    let whole = point.floor();
    let index = (whole as i64).rem_euclid(STOPS as i64) as usize;
    mix(
        GRADIENT[index],
        GRADIENT[(index + 1) % STOPS],
        point - whole,
    )
}

fn sgr(rgb: (u8, u8, u8), background: bool) -> String {
    format!(
        "\x1b[{};2;{};{};{}m",
        if background { 48 } else { 38 },
        rgb.0,
        rgb.1,
        rgb.2
    )
}

/// `text` without its SGR escapes.
fn visible(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            let mut params = String::new();
            for next in chars.by_ref() {
                if next == 'm' {
                    break;
                }
                params.push(next);
            }
            if params.chars().all(|c| c.is_ascii_digit() || c == ';') {
                continue;
            }
            out.push('\x1b');
            out.push('[');
            out.push_str(&params);
            continue;
        }
        out.push(ch);
    }
    out
}

fn gradient(text: &str, start: f64, span: f64) -> String {
    if text.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let last = (chars.len() - 1).max(1) as f64;
    let mut out = String::new();
    for (index, ch) in chars.iter().enumerate() {
        out.push_str(&sgr(ramp_at(start + span * index as f64 / last), false));
        out.push(*ch);
    }
    out.push_str(RESET);
    out
}

fn clip(text: &str, width: isize) -> String {
    if width <= 0 {
        return String::new();
    }
    let width = width as usize;
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= width {
        return text.to_string();
    }
    if width == 1 {
        return "…".to_string();
    }
    let mut out: String = chars[..width - 1].iter().collect();
    out.push('…');
    out
}

fn fit(text: &str, width: usize) -> String {
    let shown = visible(text).chars().count();
    let mut out = text.to_string();
    if width > shown {
        out.push_str(&" ".repeat(width - shown));
    }
    out
}

fn bar(fraction: f64, width: usize, colour: bool, shift: f64) -> String {
    let width = width.max(1);
    let share = fraction.clamp(0.0, 1.0);
    let filled = (share * width as f64) as usize;
    let mut out = String::new();
    for index in 0..width {
        if index < filled {
            if colour {
                out.push_str(&sgr(ramp_at(shift + index as f64 / width as f64), false));
                out.push('█');
            } else {
                out.push('#');
            }
        } else {
            out.push_str(if colour { "░" } else { "-" });
        }
    }
    if colour {
        out.push_str(RESET);
    }
    out
}

// -------------------------------------------------------------------- records

#[derive(Clone, Debug)]
struct Row {
    key: String,
    label: String,
    detail: String,
    note: String,
    toggle: Option<bool>,
}

impl Row {
    fn new(key: &str, label: &str, detail: &str, note: &str) -> Self {
        Self {
            key: key.to_string(),
            label: label.to_string(),
            detail: detail.to_string(),
            note: note.to_string(),
            toggle: None,
        }
    }
}

// The kinds, from `zaku_webapp.KINDS`: sorted by id, with the subject each one
// answers and the flags it understands.
struct Kind {
    id: &'static str,
    about: &'static str,
    subject: &'static str,
    flags: &'static [&'static str],
    value_flags: &'static [&'static str],
}

const KINDS: &[Kind] = &[
    Kind {
        id: "archive",
        about: "pack the whole patched folder to send it on",
        subject: "folder",
        flags: &["dry_run", "tools_list"],
        value_flags: &["extras", "format", "tag", "zip_path"],
    },
    Kind {
        id: "auto",
        about: "download, patch and fix, in that order",
        subject: "app",
        flags: &[
            "allow_in_steam_library",
            "api_emulator",
            "dry_run",
            "game_fixes",
            "include_language",
            "steamless",
        ],
        value_flags: &["branch", "os", "out", "provider"],
    },
    Kind {
        id: "crack",
        about: "package the patch as a zip",
        subject: "folder",
        flags: &["dry_run"],
        value_flags: &["zip_path"],
    },
    Kind {
        id: "fix",
        about: "patch it so it runs without Steam",
        subject: "folder",
        flags: &[
            "api_emulator",
            "dry_run",
            "force",
            "no_steamless",
            "restore",
        ],
        value_flags: &["appid"],
    },
    Kind {
        id: "fixapply",
        about: "apply a fix archive to a game folder. One-way, and recorded",
        subject: "folder",
        flags: &["dry_run", "force"],
        value_flags: &["appid", "fix_id", "fix_title", "from"],
    },
    Kind {
        id: "fixes",
        about: "ask one of the four fix catalogues about a title",
        subject: "app",
        flags: &["crakfiles", "dry_run", "fetch", "hvauto", "ryuu"],
        value_flags: &["out", "slot"],
    },
    Kind {
        id: "getraw",
        about: "download explicit depot:manifest pairs (no lua needed)",
        subject: "pairs",
        flags: &["dry_run", "keep_going"],
        value_flags: &["app_id", "depotkey", "keys_file", "out"],
    },
    Kind {
        id: "luatools",
        about: "download a package's depots",
        subject: "package",
        flags: &["dry_run", "validate"],
        value_flags: &["out"],
    },
    Kind {
        id: "scan",
        about: "report what a game needs",
        subject: "folder",
        flags: &["json", "quiet"],
        value_flags: &[],
    },
    Kind {
        id: "upload",
        about: "send an archive to the public hosts, and print the links",
        subject: "file",
        flags: &["dry_run"],
        value_flags: &["to"],
    },
    Kind {
        id: "verify",
        about: "re-check a download against its manifest",
        subject: "app",
        flags: &["dry_run", "validate"],
        value_flags: &["out"],
    },
];

const DOWNLOAD_KINDS: [&str; 5] = ["auto", "luatools", "verify", "getraw", "fixes"];

fn kind_spec(kind: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.id == kind)
}

fn subject_of(key: &str) -> &'static str {
    match key {
        "directory" => "folder",
        "app" => "app",
        "package" => "package",
        "pairs" => "pairs",
        "file" => "file",
        _ => "app",
    }
}

// --------------------------------------------------------------- value helpers

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

fn field(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Null)
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => "None".to_string(),
        other => other.to_string(),
    }
}

/// `str(value or "")` for a string-or-missing field.
fn str_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(v) if truthy(v) => text(v),
        _ => String::new(),
    }
}

fn float_of(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn int_of(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

fn as_str_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(s) => Some(s.clone()),
                Value::Null => None,
                other => Some(text(other)),
            })
            .collect(),
        _ => Vec::new(),
    }
}

// ------------------------------------------------------------------- parallel

fn human(count: i64) -> String {
    let step = 1024.0f64;
    let mut value = count as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < step || unit == "TiB" {
            return if unit == "B" {
                format!("{value:.0} {unit}")
            } else {
                format!("{value:.2} {unit}")
            };
        }
        value /= step;
    }
    format!("{value:.2} TiB")
}

fn human_rate(per_second: f64) -> String {
    if per_second <= 0.0 {
        return "-".to_string();
    }
    if per_second < 1024.0 {
        return format!("{per_second:.0} B/s");
    }
    format!("{}/s", human(per_second.trunc() as i64))
}

fn duration(seconds: f64) -> String {
    let total = seconds.max(0.0) as i64;
    if total < 60 {
        format!("{total}s")
    } else if total < 3600 {
        format!("{}m{:02}s", total / 60, total % 60)
    } else {
        format!("{}h{:02}m", total / 3600, (total % 3600) / 60)
    }
}

// ---------------------------------------------------------------------- rows

fn sources_rows(entries: &[Value]) -> Vec<Row> {
    let mut rows = vec![
        Row::new(
            "app",
            "download a game",
            "an app id or a name; several at once, separated",
            "",
        ),
        Row::new(
            "pairs",
            "download by depot",
            "depot:manifest pairs; no lua, no package",
            "",
        ),
        Row::new(
            "package",
            "download a package",
            "a .lua whose depots are downloaded",
            "",
        ),
        Row::new(
            "directory",
            "a folder on disk",
            "scan, patch or pack any path",
            "",
        ),
        Row::new(
            "file",
            "upload an archive",
            "send a file to the public hosts, and get the links back",
            "",
        ),
    ];
    for row in entries {
        let dest = str_or_empty(row.get("dest"));
        let appid = field(row, "appid");
        let appid_text = if truthy(&appid) {
            text(&appid)
        } else {
            "?".to_string()
        };
        let name = str_or_empty(row.get("name"));
        let label = if !name.is_empty() {
            name
        } else {
            appid_text.clone()
        };
        let size = human(int_of(row.get("size_on_disk")));
        let branch = str_or_empty(row.get("branch"));
        let detail = [appid_text, size, branch]
            .into_iter()
            .filter(|bit| !bit.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let there = row.get("there").and_then(Value::as_bool).unwrap_or(false);
        rows.push(Row::new(
            &format!("folder:{dest}"),
            &label,
            &detail,
            if there { "" } else { "gone" },
        ));
    }
    rows
}

fn action_rows(subject: &str) -> Vec<Row> {
    KINDS
        .iter()
        .filter(|k| k.subject == subject)
        .map(|k| Row::new(k.id, k.id, k.about, ""))
        .collect()
}

fn folder_extra_rows(subject: &str) -> Vec<Row> {
    if subject != "folder" {
        return Vec::new();
    }
    vec![Row::new(
        "add",
        "add it to the library",
        "remember this folder, so it appears above",
        "",
    )]
}

fn default_options(kind: &str) -> Map<String, Value> {
    let mut out = Map::new();
    if kind == "auto" {
        out.insert("api_emulator".to_string(), Value::Bool(true));
    }
    out
}

fn option_rows(kind: &str, chosen: &Map<String, Value>, hints: &HashMap<&str, String>) -> Vec<Row> {
    let spec = kind_spec(kind);
    let mut rows: Vec<Row> = Vec::new();
    if let Some(spec) = spec {
        let mut flags: Vec<&str> = spec.flags.to_vec();
        flags.sort_unstable();
        for name in flags {
            let on = chosen.get(name).map(truthy).unwrap_or(false);
            rows.push(Row {
                key: name.to_string(),
                label: format!("--{}", name.replace('_', "-")),
                detail: String::new(),
                note: if on { "on" } else { "off" }.to_string(),
                toggle: Some(on),
            });
        }
        let mut values: Vec<&str> = spec.value_flags.to_vec();
        values.sort_unstable();
        for name in values {
            let typed = chosen.get(name).filter(|v| truthy(v)).cloned();
            let detail = if let Some(typed) = &typed {
                text(typed)
            } else if name == "out" {
                "the server's root".to_string()
            } else {
                hints.get(name).cloned().unwrap_or_default()
            };
            rows.push(Row {
                key: name.to_string(),
                label: format!("--{}", name.replace('_', "-")),
                detail,
                note: if typed.is_some() {
                    "value".to_string()
                } else {
                    String::new()
                },
                toggle: None,
            });
        }
    }
    let has_out = spec
        .map(|s| s.value_flags.contains(&"out"))
        .unwrap_or(false);
    if DOWNLOAD_KINDS.contains(&kind) && !has_out {
        rows.push(Row::new("", "--out", "the server's root", "added"));
    }
    rows
}

fn fixes_menu(
    game: &str,
    source: &str,
    out: &str,
    answers: Option<&Value>,
    branch: &str,
) -> Vec<Row> {
    let mut rows = vec![
        Row::new(
            "game",
            "game",
            if game.is_empty() {
                "an app id or a game name"
            } else {
                game
            },
            "type",
        ),
        Row::new(
            "out",
            "fetch into",
            if out.is_empty() {
                "the server's root"
            } else {
                out
            },
            "type",
        ),
    ];
    for (ident, label, _) in FIX_SOURCES {
        rows.push(Row::new(
            &format!("source:{ident}"),
            label,
            "",
            if *ident == source { "<" } else { "" },
        ));
    }
    rows.push(Row::new(
        "lookup",
        "look up",
        "what this catalogue publishes, and nothing is written",
        "enter",
    ));
    if source == "ryuu" {
        rows.push(Row::new(
            "request:update",
            "ask Ryuu for an update",
            "the fix for the build Steam serves now",
            "one request",
        ));
        rows.push(Row::new(
            "request:game",
            "ask Ryuu to add this title",
            "for a title its catalogue does not list",
            "one request",
        ));
        rows.push(Row::new(
            "request:branch",
            "ask Ryuu to package a branch",
            if branch.is_empty() {
                "type a branch name"
            } else {
                branch
            },
            "one request",
        ));
    }
    let fixes: Vec<Value> = answers
        .and_then(|a| a.get("fixes"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (index, fix) in fixes.iter().enumerate() {
        let mut bits: Vec<String> = Vec::new();
        for key in ["build", "size", "host"] {
            if let Some(v) = fix.get(key)
                && truthy(v)
            {
                bits.push(text(v));
            }
        }
        let slots = as_str_list(fix.get("slots"));
        if !slots.is_empty() {
            bits.push(slots.join(" + "));
        }
        let obstacle = str_or_empty(fix.get("obstacle"));
        let badges = as_str_list(fix.get("badges"));
        let applicable = match fix.get("applicable") {
            None => true,
            Some(v) => truthy(v),
        };
        let note = if !obstacle.is_empty() {
            obstacle
        } else if !badges.is_empty() {
            badges.join(", ")
        } else if !applicable {
            "not usable here".to_string()
        } else {
            String::new()
        };
        let name = str_or_empty(fix.get("name"));
        rows.push(Row::new(
            &format!("fix:{index}"),
            if name.is_empty() {
                "(the catalogue names no file)"
            } else {
                &name
            },
            &bits.join(" · "),
            &note,
        ));
    }
    if answers.as_ref().is_some_and(|answer| truthy(answer)) && fixes.is_empty() {
        rows.push(Row::new(
            "",
            "(no entry for this title)",
            "answered, and has nothing to fetch",
            "",
        ));
    }
    rows
}

fn runs_rows(jobs: &[Value]) -> Vec<Row> {
    let mut rows = Vec::new();
    for job in jobs.iter().rev() {
        let fraction = float_of(job.get("fraction")).max(0.0);
        let mut bits: Vec<String> = vec![
            str_or_empty(job.get("phase")),
            format!("{:.0}%", fraction * 100.0),
        ];
        if job.get("total").map(truthy).unwrap_or(false) {
            bits.push(human_rate(float_of(job.get("rate"))));
        }
        let detail = bits
            .into_iter()
            .filter(|b| !b.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let title = str_or_empty(job.get("title"));
        rows.push(Row::new(
            &str_or_empty(job.get("id")),
            if title.is_empty() { "?" } else { &title },
            &detail,
            &str_or_empty(job.get("state")),
        ));
    }
    rows
}

fn creds_rows(entries: &[Value]) -> Vec<Row> {
    entries
        .iter()
        .map(|entry| {
            let note = if entry.get("from_env").map(truthy).unwrap_or(false) {
                "from the environment"
            } else if entry.get("ready").map(truthy).unwrap_or(false) {
                "stored here"
            } else {
                "not set"
            };
            let id = str_or_empty(entry.get("id"));
            let label = str_or_empty(entry.get("label"));
            rows_label(&id, &label, &str_or_empty(entry.get("about")), note)
        })
        .collect()
}

fn rows_label(id: &str, label: &str, about: &str, note: &str) -> Row {
    Row::new(
        &format!("cred:{id}"),
        if label.is_empty() {
            if id.is_empty() { "?" } else { id }
        } else {
            label
        },
        about,
        note,
    )
}

// ----------------------------------------------------------------- questions

enum AskKind {
    Describe,
    Lookup { label: String, game: String },
    Request,
    Verify,
}

struct Ask {
    what: String,
    kind: AskKind,
    slot: Arc<Mutex<Option<Result<Value, String>>>>,
}

// ----------------------------------------------------------------- the state

struct App {
    server: Arc<Server>,
    colour: bool,
    size: (usize, usize),
    stage: String,
    focus_from: String,
    cursor: usize,
    message: String,
    subject: String,
    target: String,
    targets: Vec<String>,
    kind: String,
    options: Map<String, Value>,
    job: Option<Arc<Job>>,
    live: Value,
    status: Map<String, Value>,
    scroll: bool,
    editing: bool,
    edit: String,
    edit_field: String,
    mask: bool,
    stage_since: f64,
    entries: Vec<Value>,
    fix_game: String,
    fix_source: String,
    fix_out: String,
    fix_branch: String,
    answers: Option<Value>,
    creds: Vec<Value>,
    tasks: Vec<Ask>,
    job_rows: Vec<Value>,
}

fn read_library(server: &Server) -> Result<Vec<Value>, String> {
    Ok(server.library_entries())
}

impl App {
    fn new(server: Arc<Server>, colour: bool, size: (usize, usize)) -> Self {
        let mut message = String::new();
        let entries = match read_library(&server) {
            Ok(rows) => rows,
            Err(exc) => {
                message = format!("the library could not be read: {exc}");
                Vec::new()
            }
        };
        let mut app = Self {
            server,
            colour,
            size,
            stage: "sources".to_string(),
            focus_from: "sources".to_string(),
            cursor: 0,
            message,
            subject: String::new(),
            target: String::new(),
            targets: Vec::new(),
            kind: String::new(),
            options: Map::new(),
            job: None,
            live: json!({}),
            status: Map::new(),
            scroll: false,
            editing: false,
            edit: String::new(),
            edit_field: String::new(),
            mask: false,
            stage_since: 0.0,
            entries,
            fix_game: String::new(),
            fix_source: FIX_SOURCES
                .first()
                .map(|(id, _, _)| (*id).to_string())
                .unwrap_or_default(),
            fix_out: String::new(),
            fix_branch: String::new(),
            answers: None,
            creds: Vec::new(),
            tasks: Vec::new(),
            job_rows: Vec::new(),
        };
        app.local();
        app.read_jobs();
        app.describe();
        app
    }

    fn local(&mut self) {
        let root = if self.server.root.is_empty() {
            str_or_empty(self.status.get("root"))
        } else {
            self.server.root.clone()
        };
        self.status
            .insert("root".to_string(), Value::String(root.clone()));
        let suggested = if !self.server.suggested_root.is_empty() {
            self.server.suggested_root.clone()
        } else {
            let existing = str_or_empty(self.status.get("suggested_root"));
            if existing.is_empty() { root } else { existing }
        };
        self.status
            .insert("suggested_root".to_string(), Value::String(suggested));
        self.status
            .insert("max_running".to_string(), json!(self.server.max_running));
        if self.fix_out.is_empty() {
            self.fix_out = str_or_empty(self.status.get("suggested_root"));
        }
    }

    fn describe(&mut self) {
        let server = Arc::clone(&self.server);
        self.ask("the server", AskKind::Describe, move || Ok(server.status()));
    }

    fn read_jobs(&mut self) {
        self.job_rows = self.server.jobs.all();
    }

    fn refresh(&mut self) {
        if self.stage == "sources" {
            self.entries = match read_library(&self.server) {
                Ok(rows) => rows,
                Err(exc) => {
                    self.message = format!("the library could not be read: {exc}");
                    Vec::new()
                }
            };
        }
        self.local();
        self.read_jobs();
    }

    fn rows(&self) -> Vec<Row> {
        match self.stage.as_str() {
            "sources" => sources_rows(&self.entries),
            "actions" => {
                let mut rows = action_rows(&self.subject);
                if self.subject == "folder" {
                    rows.extend(folder_extra_rows(&self.subject));
                }
                rows
            }
            "options" => option_rows(&self.kind, &self.options, &self.hints()),
            "fixes" => fixes_menu(
                &self.fix_game,
                &self.fix_source,
                &self.fix_out,
                self.answers.as_ref(),
                &self.fix_branch,
            ),
            "runs" => runs_rows(&self.job_rows),
            "creds" => creds_rows(&self.creds),
            _ => Vec::new(),
        }
    }

    fn hints(&self) -> HashMap<&'static str, String> {
        let choices = as_str_list(self.status.get("os_choices"));
        let providers: Vec<String> = self
            .status
            .get("providers")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let name = str_or_empty(item.get("name"));
                        if name.is_empty() { None } else { Some(name) }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut hints = HashMap::new();
        hints.insert("os", choices.join("|"));
        hints.insert("provider", providers.join("|"));
        hints
    }

    fn selected(&self) -> Option<Row> {
        let rows = self.rows();
        if rows.is_empty() {
            return None;
        }
        Some(rows[self.cursor.min(rows.len() - 1)].clone())
    }

    fn footer(&self) -> String {
        if self.editing {
            return "typing · enter to take it · esc to abandon".to_string();
        }
        match self.stage.as_str() {
            "sources" => {
                "up/down · enter choose or type · tab views · r rescan · q quit".to_string()
            }
            "actions" => {
                "up/down · enter flags · r run now · esc back · tab views · q quit".to_string()
            }
            "options" => {
                "up/down · space toggle · e edit · enter run · esc back · q quit".to_string()
            }
            "run" => "x stop · l log · esc back (the run keeps going) · q quit".to_string(),
            "done" => "enter back to the list · r run it again · q quit".to_string(),
            "runs" => {
                "up/down · enter open · x stop · s stop all · c clear · tab · q quit".to_string()
            }
            "fixes" => {
                "up/down · enter type/choose/fetch · r ask again · a secrets · q quit".to_string()
            }
            _ => "up/down · enter store · v verify · d forget · tab views · q quit".to_string(),
        }
    }

    // -- keys ----------------------------------------------------------

    fn on_key(&mut self, key: &str) -> Option<&'static str> {
        if self.editing {
            if key == "ctrl-c" {
                return Some("quit");
            }
            self.typing(key);
            return None;
        }
        if key == "ctrl-c" || key == "q" {
            return Some("quit");
        }
        if key == "tab" {
            self.cycle();
            return None;
        }

        let rows = self.rows();
        if (key == "up" || key == "k") && !rows.is_empty() {
            self.cursor = self.cursor.saturating_sub(1);
            self.message.clear();
        } else if (key == "down" || key == "j") && !rows.is_empty() {
            self.cursor = (self.cursor + 1).min(rows.len() - 1);
            self.message.clear();
        } else if key == "esc" {
            self.back();
        } else {
            match self.stage.as_str() {
                "sources" => {
                    self.sources_key(key);
                }
                "actions" => {
                    self.actions_key(key);
                }
                "options" => {
                    self.options_key(key);
                }
                "runs" => {
                    self.runs_key(key);
                }
                "fixes" => {
                    self.fixes_key(key);
                }
                "creds" => {
                    self.creds_key(key);
                }
                "run" => {
                    if key == "x" {
                        self.stop();
                    } else if key == "l" {
                        self.scroll = !self.scroll;
                    }
                }
                "done" => {
                    if key == "enter" {
                        self.back();
                    } else if key == "r" {
                        return self.start();
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn sources_key(&mut self, key: &str) {
        let row = self.selected();
        if key == "r" {
            self.entries = read_library(&self.server).unwrap_or_default();
            self.message = format!("{} in the library", self.entries.len());
            return;
        }
        if row.is_none() || key != "enter" {
            return;
        }
        let row = row.unwrap();
        if row.key.contains(':') {
            let dest = row
                .key
                .split_once(':')
                .map(|(_, d)| d.to_string())
                .unwrap_or_default();
            if row.note == "gone" {
                self.message = format!("that folder is not there any more: {dest}");
                return;
            }
            self.chosen("folder", &dest);
            return;
        }
        self.editing = true;
        self.edit.clear();
        self.mask = false;
        self.message.clear();
    }

    fn actions_key(&mut self, key: &str) {
        let row = self.selected();
        if key == "r" {
            self.run_now(row);
            return;
        }
        if key != "enter" {
            return;
        }
        if let Some(row) = row
            && row.key == "add"
        {
            self.add_to_library();
            return;
        }
        self.choose_kind();
    }

    fn typing(&mut self, key: &str) {
        if key == "enter" {
            let text_value = self.edit.trim().to_string();
            self.editing = false;
            self.mask = false;
            if text_value.is_empty() {
                self.message = "nothing typed".to_string();
                return;
            }
            if self.stage == "options" {
                let field = std::mem::take(&mut self.edit_field);
                self.options
                    .insert(field.clone(), Value::String(text_value.clone()));
                if field == "out" {
                    self.message = self.folder_note(&text_value);
                }
                return;
            }
            if self.stage == "fixes" {
                let field = std::mem::take(&mut self.edit_field);
                match field.as_str() {
                    "game" => {
                        self.fix_game = text_value;
                        self.answers = None;
                        self.cursor = 0;
                    }
                    "out" => self.fix_out = text_value,
                    "branch" => self.fix_branch = text_value,
                    _ => {}
                }
                return;
            }
            if self.stage == "creds" {
                let field = std::mem::take(&mut self.edit_field);
                self.store(&field, &text_value);
                return;
            }
            let row = self.selected();
            let key_name = match &row {
                Some(row) if !row.key.contains(':') => row.key.clone(),
                _ => String::new(),
            };
            self.chosen(subject_of(&key_name), &text_value);
            return;
        }
        if key == "esc" {
            self.editing = false;
            self.edit.clear();
            self.edit_field.clear();
            self.mask = false;
            self.message.clear();
            return;
        }
        if key == "backspace" {
            self.edit.pop();
            return;
        }
        let mut chars = key.chars();
        if let (Some(ch), None) = (chars.next(), chars.next())
            && !ch.is_control()
        {
            self.edit.push(ch);
        }
    }

    fn chosen(&mut self, subject: &str, target: &str) {
        self.subject = subject.to_string();
        self.target = target.to_string();
        self.targets = if subject == "app" {
            split_targets(target)
        } else {
            vec![target.to_string()]
        };
        self.stage = "actions".to_string();
        self.cursor = 0;
        self.message = if self.targets.len() > 1 {
            format!("{} targets, one run each", self.targets.len())
        } else {
            String::new()
        };
    }

    fn choose_kind(&mut self) {
        let row = self.selected();
        let Some(row) = row else { return };
        if row.key.is_empty() {
            return;
        }
        self.kind = row.key.clone();
        self.options = default_options(&row.key);
        self.stage = "options".to_string();
        self.cursor = 0;
        self.message.clear();
    }

    fn run_now(&mut self, row: Option<Row>) -> Option<&'static str> {
        let Some(row) = row else {
            self.message = "that row is not a run: enter for it".to_string();
            return None;
        };
        if !KINDS.iter().any(|k| k.id == row.key) {
            self.message = "that row is not a run: enter for it".to_string();
            return None;
        }
        if row.key != self.kind {
            self.kind = row.key.clone();
            self.options = default_options(&row.key);
        }
        self.start()
    }

    fn options_key(&mut self, key: &str) {
        let row = self.selected();
        if key == "enter" {
            self.start();
            return;
        }
        let Some(row) = row else { return };
        if row.key.is_empty() {
            return;
        }
        if key == "space" {
            let Some(toggle) = row.toggle else {
                self.message = format!("--{} takes a value: e", row.key.replace('_', "-"));
                return;
            };
            self.options.insert(row.key.clone(), Value::Bool(!toggle));
            return;
        }
        if key == "e" && row.toggle.is_none() {
            self.editing = true;
            self.mask = false;
            self.edit_field = row.key.clone();
            self.edit = str_or_empty(self.options.get(&row.key));
        }
    }

    fn runs_key(&mut self, key: &str) {
        let row = self.selected();
        if key == "enter"
            && let Some(row) = row.as_ref()
            && !row.key.is_empty()
        {
            match self.server.jobs.get(&row.key) {
                Some(job) => self.focus(job, "runs"),
                None => {
                    self.message = "that run is no longer in the queue".to_string();
                    self.read_jobs();
                }
            }
            return;
        }
        if key == "x"
            && let Some(row) = row.as_ref()
            && !row.key.is_empty()
        {
            self.cancel(&row.key);
            return;
        }
        if key == "s" {
            self.stop_all();
        } else if key == "c" {
            let gone = self.server.clear_finished();
            self.message = if gone > 0 {
                format!("cleared {gone} finished run(s)")
            } else {
                "nothing to clear".to_string()
            };
            self.read_jobs();
        }
    }

    fn fixes_key(&mut self, key: &str) {
        let row = self.selected();
        if key == "a" {
            self.stage = "creds".to_string();
            self.cursor = 0;
            self.message.clear();
            return;
        }
        if key == "r" {
            self.lookup();
            return;
        }
        if key != "enter" {
            return;
        }
        let Some(row) = row else { return };
        if row.key == "game" || row.key == "out" || row.key == "branch" {
            self.editing = true;
            self.mask = false;
            self.edit_field = row.key.clone();
            self.edit = match row.key.as_str() {
                "game" => self.fix_game.clone(),
                "out" => self.fix_out.clone(),
                "branch" => self.fix_branch.clone(),
                _ => String::new(),
            };
            return;
        }
        if let Some(rest) = row.key.strip_prefix("source:") {
            self.fix_source = rest.to_string();
            self.answers = None;
            self.cursor = 0;
            let label = FIX_SOURCES
                .iter()
                .find(|(id, _, _)| *id == rest)
                .map(|(_, label, _)| (*label).to_string())
                .unwrap_or_else(|| rest.to_string());
            self.message = format!("asking {label}: enter on look up");
            return;
        }
        if row.key == "lookup" {
            self.lookup();
            return;
        }
        if let Some(kind) = row.key.strip_prefix("request:") {
            self.request(kind);
            return;
        }
        if let Some(index) = row.key.strip_prefix("fix:")
            && let Ok(index) = index.parse::<usize>()
        {
            self.fetch(index);
        }
    }

    fn creds_key(&mut self, key: &str) {
        let row = self.selected();
        let Some(row) = row else { return };
        let Some(service) = row.key.strip_prefix("cred:") else {
            return;
        };
        if service.is_empty() {
            return;
        }
        let service = service.to_string();
        if key == "enter" {
            self.editing = true;
            self.mask = true;
            self.edit_field = service;
            self.edit.clear();
            self.message =
                "typing a value · it goes to a 0600 file and is never read back".to_string();
        } else if key == "v" {
            self.verify(&service);
        } else if key == "d" {
            self.forget(&service);
        }
    }

    // -- doing ---------------------------------------------------------

    fn add_to_library(&mut self) {
        match self.server.add_library(&self.target) {
            Err(exc) => {
                self.message = if exc.is_empty() {
                    "not added".to_string()
                } else {
                    exc
                };
            }
            Ok(answer) => {
                let added = str_or_empty(answer.get("added"));
                self.message = format!(
                    "added {}",
                    if added.is_empty() {
                        &self.target
                    } else {
                        &added
                    }
                );
                self.entries = read_library(&self.server).unwrap_or_default();
            }
        }
    }

    fn folder_note(&self, text_value: &str) -> String {
        let answer = self.server.folder_answer(text_value);
        if answer.get("refuses").map(truthy).unwrap_or(false) {
            return format!(
                "{text_value} is refused ({}); turn on --allow-in-steam-library to override",
                str_or_empty(answer.get("code"))
            );
        }
        String::new()
    }

    fn lookup(&mut self) {
        let mut game = self.fix_game.trim().to_string();
        if game.is_empty() && self.subject == "app" {
            game = self.target.trim().to_string();
        }
        if game.is_empty() {
            self.message = "type an app id or a name first".to_string();
            return;
        }
        let source = self.fix_source.clone();
        let Some((_, label, _)) = FIX_SOURCES.iter().find(|(id, _, _)| *id == source) else {
            self.message = "no fix source to ask".to_string();
            return;
        };
        let label = (*label).to_string();
        let lookup_source = source.clone();
        let lookup_game = game.clone();
        self.ask(
            &label,
            AskKind::Lookup {
                label: label.clone(),
                game: game.clone(),
            },
            move || Ok(fixes_lookup(&lookup_game, &lookup_source)),
        );
    }

    fn request(&mut self, kind: &str) {
        let mut game = self.fix_game.trim().to_string();
        if game.is_empty() {
            game = self.target.trim().to_string();
        }
        if game.is_empty() {
            self.message = "type an app id first".to_string();
            return;
        }
        let branch = self.fix_branch.trim().to_string();
        if kind == "branch" && branch.is_empty() {
            self.message = "a branch ask needs a branch name".to_string();
            return;
        }
        let req_kind = kind.to_string();
        let req_game = game.clone();
        let req_branch = branch.clone();
        self.ask(&format!("Ryuu ({kind})"), AskKind::Request, move || {
            Ok(ryuu_request_answer(&req_game, &req_kind, &req_branch))
        });
    }

    fn fetch(&mut self, index: usize) {
        let answer = self.answers.clone().unwrap_or_else(|| json!({}));
        let fixes = answer
            .get("fixes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if index >= fixes.len() {
            return;
        }
        let fix = &fixes[index];
        if truthy(&field(fix, "obstacle")) {
            self.message = str_or_empty(fix.get("obstacle"));
            return;
        }
        let applicable = match fix.get("applicable") {
            None => true,
            Some(v) => truthy(v),
        };
        if !applicable {
            self.message = "that entry is not usable here".to_string();
            return;
        }
        let mut options = Map::new();
        let option = FIX_SOURCES
            .iter()
            .find(|(id, _, _)| *id == self.fix_source)
            .map(|(_, _, option)| *option)
            .unwrap_or("");
        if !option.is_empty() {
            options.insert(option.to_string(), Value::Bool(true));
        }
        if self.fix_source == "lua" {
            let slots = as_str_list(fix.get("slots"));
            if !slots.iter().any(|s| s == "fix") {
                self.message = "that release has no archive: only a manifest slot, which `zaku fixes --fetch` fetches with the game".to_string();
                return;
            }
            options.insert("fetch".to_string(), Value::Bool(true));
            options.insert("slot".to_string(), Value::String("fix".to_string()));
        }
        if !self.fix_out.is_empty() {
            options.insert("out".to_string(), Value::String(self.fix_out.clone()));
        }
        let appid = str_or_empty(answer.get("appid"));
        let target = if !appid.is_empty() {
            appid
        } else if !self.fix_game.is_empty() {
            self.fix_game.clone()
        } else {
            self.target.clone()
        };
        match self
            .server
            .start_job_handle("fixes", &target, &Value::Object(options.clone()))
        {
            Ok(job) => self.focus(job, "fixes"),
            Err((_, message)) => {
                self.message = if message.is_empty() {
                    "the fetch could not be started".to_string()
                } else {
                    message
                };
            }
        }
    }

    fn store(&mut self, service: &str, value: &str) {
        match self.server.store_credential(service, value) {
            Err(exc) => {
                let trimmed = exc.trim_matches('\'').to_string();
                self.message = if trimmed.is_empty() {
                    "not stored".to_string()
                } else {
                    trimmed
                };
            }
            Ok(answer) => {
                let creds = answer.get("credentials").and_then(Value::as_array).cloned();
                if let Some(creds) = creds
                    && !creds.is_empty()
                {
                    self.creds = creds;
                }
                self.status
                    .insert("credentials".to_string(), Value::Array(self.creds.clone()));
                let label = self
                    .creds
                    .iter()
                    .find(|entry| str_or_empty(entry.get("id")) == service)
                    .map(|entry| str_or_empty(entry.get("label")))
                    .filter(|label| !label.is_empty())
                    .unwrap_or_else(|| service.to_string());
                self.message = format!("{label} stored. The value is never read back.");
            }
        }
    }

    fn verify(&mut self, service: &str) {
        let server = Arc::clone(&self.server);
        let name = service.to_string();
        self.ask(service, AskKind::Verify, move || {
            Ok(test_credential(&server, &name))
        });
    }

    fn forget(&mut self, service: &str) {
        match self.server.clear_credential(service) {
            Err(exc) => {
                let trimmed = exc.trim_matches('\'').to_string();
                self.message = if trimmed.is_empty() {
                    "not removed".to_string()
                } else {
                    trimmed
                };
            }
            Ok(answer) => {
                if let Some(creds) = answer.get("credentials").and_then(Value::as_array).cloned()
                    && !creds.is_empty()
                {
                    self.creds = creds;
                }
                self.status
                    .insert("credentials".to_string(), Value::Array(self.creds.clone()));
                self.message = if answer.get("removed").map(truthy).unwrap_or(false) {
                    format!("{service} forgotten")
                } else {
                    format!("{service} had nothing stored")
                };
            }
        }
    }

    fn ask(
        &mut self,
        what: &str,
        kind: AskKind,
        work: impl FnOnce() -> Result<Value, String> + Send + 'static,
    ) {
        if self.tasks.len() >= 4 {
            self.message = "too many questions in flight: wait for one".to_string();
            return;
        }
        let slot: Arc<Mutex<Option<Result<Value, String>>>> = Arc::new(Mutex::new(None));
        let worker = Arc::clone(&slot);
        std::thread::spawn(move || {
            let result = work();
            if let Ok(mut guard) = worker.lock() {
                *guard = Some(result);
            }
        });
        self.tasks.push(Ask {
            what: what.to_string(),
            kind,
            slot,
        });
        self.message = format!("asking {what}…");
    }

    fn apply(&mut self, kind: AskKind, result: Result<Value, String>, what: &str) {
        match kind {
            AskKind::Describe => match result {
                Err(error) => {
                    self.message = format!("the server could not describe itself: {error}");
                }
                Ok(answer) => {
                    if let Some(map) = answer.as_object() {
                        for (key, value) in map {
                            self.status.insert(key.clone(), value.clone());
                        }
                    }
                    if let Some(creds) = answer.get("credentials").and_then(Value::as_array)
                        && !creds.is_empty()
                    {
                        self.creds = creds.clone();
                    }
                    if self.fix_out.is_empty() {
                        self.fix_out = str_or_empty(answer.get("suggested_root"));
                    }
                }
            },
            AskKind::Lookup { label, game } => match result {
                Err(error) => {
                    self.answers = None;
                    self.message = error;
                }
                Ok(answer) => {
                    if !answer.get("ok").map(truthy).unwrap_or(false) {
                        self.answers = None;
                        let err = str_or_empty(answer.get("error"));
                        self.message = if err.is_empty() {
                            "the catalogue could not be read".to_string()
                        } else {
                            err
                        };
                        return;
                    }
                    if truthy(&answer.get("appid").cloned().unwrap_or(Value::Null)) {
                        self.fix_game = text(&field(&answer, "appid"));
                    }
                    let count = int_of(answer.get("count"));
                    self.cursor = 0;
                    let shown_label = {
                        let l = str_or_empty(answer.get("label"));
                        if l.is_empty() { label } else { l }
                    };
                    self.message = if count != 0 {
                        format!("{shown_label}: {count} fix(es)")
                    } else {
                        let shown_game = {
                            let g = str_or_empty(answer.get("game"));
                            if g.is_empty() { game } else { g }
                        };
                        format!("{shown_label} has no entry for {shown_game}")
                    };
                    self.answers = Some(answer);
                }
            },
            AskKind::Request => match result {
                Err(error) => self.message = error,
                Ok(answer) => {
                    let detail = str_or_empty(answer.get("detail"));
                    if !detail.is_empty() {
                        self.message = detail;
                    } else if truthy(&answer.get("status").cloned().unwrap_or(Value::Null)) {
                        self.message = format!("Ryuu answered {}", text(&field(&answer, "status")));
                    } else {
                        self.message = "no answer".to_string();
                    }
                }
            },
            AskKind::Verify => match result {
                Err(error) => self.message = error,
                Ok(answer) => {
                    let detail = str_or_empty(answer.get("detail"));
                    if !detail.is_empty() {
                        self.message = detail;
                    } else if answer.get("ok").map(truthy).unwrap_or(false) {
                        self.message = "works".to_string();
                    } else {
                        self.message = "no answer".to_string();
                    }
                }
            },
        }
        let _ = what;
    }

    fn start(&mut self) -> Option<&'static str> {
        self.message.clear();
        let targets = if self.targets.is_empty() {
            vec![self.target.clone()]
        } else {
            self.targets.clone()
        };
        let mut started: Vec<Arc<Job>> = Vec::new();
        for target in &targets {
            match self.server.start_job_handle(
                &self.kind,
                target,
                &Value::Object(self.options.clone()),
            ) {
                Ok(job) => started.push(job),
                Err((_, message)) => {
                    self.message = if message.is_empty() {
                        format!("{} could not be started", self.kind)
                    } else {
                        message
                    };
                    break;
                }
            }
        }
        if started.is_empty() {
            return None;
        }
        if started.len() == 1 {
            let job = started.remove(0);
            self.focus(job, "options");
            return None;
        }
        self.stage = "runs".to_string();
        self.cursor = 0;
        self.scroll = false;
        self.message = format!("{} queued", started.len());
        self.read_jobs();
        None
    }

    fn focus(&mut self, job: Arc<Job>, from_stage: &str) {
        self.live = job.to_dict();
        self.job = Some(job);
        self.focus_from = if from_stage == "runs" || from_stage == "fixes" {
            from_stage.to_string()
        } else {
            "sources".to_string()
        };
        self.stage = "run".to_string();
        self.cursor = 0;
        self.scroll = false;
    }

    fn stop(&mut self) {
        if let Some(job) = &self.job {
            let id = job.id.clone();
            self.cancel(&id);
        }
    }

    fn cancel(&mut self, job_id: &str) {
        let ok = !job_id.is_empty() && self.server.jobs.cancel(job_id);
        self.message = if ok {
            "stop asked for".to_string()
        } else {
            "it has already finished".to_string()
        };
        self.read_jobs();
    }

    fn stop_all(&mut self) {
        let mut asked = 0usize;
        for job in self.server.jobs.all() {
            let state = str_or_empty(job.get("state"));
            if (state == "running" || state == "queued")
                && self.server.jobs.cancel(&str_or_empty(job.get("id")))
            {
                asked += 1;
            }
        }
        self.message = if asked > 0 {
            format!("stop asked for {asked} run(s)")
        } else {
            "nothing is running".to_string()
        };
        self.read_jobs();
    }

    fn cycle(&mut self) {
        let here = if VIEWS.contains(&self.stage.as_str()) {
            self.stage.clone()
        } else {
            "sources".to_string()
        };
        let index = VIEWS.iter().position(|v| *v == here).unwrap_or(0);
        self.stage = VIEWS[(index + 1) % VIEWS.len()].to_string();
        self.cursor = 0;
        self.scroll = false;
        self.message.clear();
        if self.stage == "sources" {
            self.entries = read_library(&self.server).unwrap_or_default();
        } else {
            self.refresh();
        }
    }

    fn back(&mut self) {
        self.message.clear();
        match self.stage.as_str() {
            "actions" => {
                self.stage = "sources".to_string();
                self.cursor = 0;
            }
            "options" => {
                self.stage = "actions".to_string();
                self.cursor = 0;
            }
            "run" | "done" => {
                self.stage = self.focus_from.clone();
                self.cursor = 0;
                self.job = None;
                self.live = json!({});
                self.scroll = false;
                self.refresh();
            }
            _ => {
                self.stage = "sources".to_string();
                self.cursor = 0;
                self.entries = read_library(&self.server).unwrap_or_default();
            }
        }
        let count = self.rows().len();
        self.cursor = self.cursor.min(count.saturating_sub(1));
    }

    // -- the job -------------------------------------------------------

    fn poll(&mut self) {
        let mut ready: Vec<Ask> = Vec::new();
        let mut pending: Vec<Ask> = Vec::new();
        for ask in self.tasks.drain(..) {
            if ask.slot.lock().map(|g| g.is_some()).unwrap_or(false) {
                ready.push(ask);
            } else {
                pending.push(ask);
            }
        }
        self.tasks = pending;
        for ask in ready {
            let result = ask
                .slot
                .lock()
                .ok()
                .and_then(|mut g| g.take())
                .unwrap_or_else(|| Err("no answer".to_string()));
            self.apply(ask.kind, result, &ask.what);
            if self.message == format!("asking {}…", ask.what) {
                self.message.clear();
            }
        }
        if let Some(job) = &self.job {
            self.live = job.to_dict();
            let state = str_or_empty(self.live.get("state"));
            if self.stage == "run" && matches!(state.as_str(), "done" | "failed" | "cancelled") {
                self.stage = "done".to_string();
                self.cursor = 0;
            }
        }
        self.read_jobs();
    }

    fn settle(&mut self, timeout: f64) {
        let deadline = Instant::now() + Duration::from_secs_f64(timeout);
        while !self.tasks.is_empty() && Instant::now() < deadline {
            self.poll();
            if !self.tasks.is_empty() {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    // -- drawing -------------------------------------------------------

    fn rhythm(&self) -> String {
        let cap = int_of(self.status.get("max_running"));
        let running = self
            .job_rows
            .iter()
            .filter(|job| str_or_empty(job.get("state")) == "running")
            .count();
        if cap == 0 {
            if running > 0 {
                format!("{running} running")
            } else {
                String::new()
            }
        } else {
            format!("{running}/{cap}")
        }
    }

    fn dials(&self, width: usize) -> String {
        if width < 60 {
            return String::new();
        }
        let running: Vec<&Value> = self
            .job_rows
            .iter()
            .filter(|job| str_or_empty(job.get("state")) == "running")
            .collect();
        let queued = self
            .job_rows
            .iter()
            .filter(|job| str_or_empty(job.get("state")) == "queued")
            .count();
        let rate: f64 = running
            .iter()
            .filter(|job| job.get("total").map(truthy).unwrap_or(false))
            .map(|job| float_of(job.get("rate")))
            .sum();
        let cap = int_of(self.status.get("max_running"));
        let mut bits: Vec<String> = vec![
            if running.is_empty() {
                "no throughput".to_string()
            } else {
                format!("{}/s", human_rate(rate))
            },
            if cap != 0 {
                format!("{}/{cap} running", running.len())
            } else {
                format!("{} running", running.len())
            },
            if queued > 0 {
                format!("{queued} waiting")
            } else {
                String::new()
            },
        ];
        if let Some(lead) = running.last() {
            let phase = str_or_empty(lead.get("phase"));
            bits.push(format!(
                "{} {:.0}% · {}",
                if phase.is_empty() { "starting" } else { &phase },
                float_of(lead.get("fraction")) * 100.0,
                str_or_empty(lead.get("title"))
            ));
        }
        clip(
            &bits
                .into_iter()
                .filter(|b| !b.is_empty())
                .collect::<Vec<_>>()
                .join("  "),
            width as isize,
        )
    }

    fn frame(&self, now: f64) -> Vec<String> {
        let width = self.size.0.max(MIN_W);
        let height = self.size.1.max(MIN_H);
        let compact = width < COMPACT_W || height < COMPACT_H;
        let intro = ease_out_cubic((now - self.stage_since) / INTRO_SECONDS);
        let body = self.body(width - if compact { 0 } else { 4 }, height, compact, intro);
        if compact {
            let mut lines = vec![self.compact_head(width, intro)];
            lines.extend(body.iter().take((height - 2).max(1)).cloned());
            while lines.len() < height - 1 {
                lines.push(String::new());
            }
            lines.push(clip(&self.footer(), width as isize));
            return lines;
        }
        self.framed(&body, width, height, intro)
    }

    fn compact_head(&self, width: usize, intro: f64) -> String {
        let rhythm = self.rhythm();
        let tail = format!(
            " · {}{}",
            self.stage,
            if rhythm.is_empty() {
                String::new()
            } else {
                format!(" · {rhythm}")
            }
        );
        let _ = width;
        if self.colour {
            format!("{}{DIM}{tail}{RESET}", gradient("zaku", 0.15 * intro, 1.0))
        } else {
            format!("zaku{tail}")
        }
    }

    fn framed(&self, body: &[String], width: usize, height: usize, intro: f64) -> Vec<String> {
        let inner = width - 4;
        let (top, side, blank, bottom): (String, &str, String, String);
        if self.colour {
            let rule = width.saturating_sub(12 + self.stage.chars().count()).max(2);
            top = format!(
                "╭─ {} {} {DIM}{}{RESET} ─╮",
                gradient("zaku", 0.15 * intro, 1.0),
                "─".repeat(rule),
                self.stage
            );
            side = "│";
            blank = " ".repeat(inner);
            bottom = format!("╰{}╯", "─".repeat(width - 2));
        } else {
            let rule = width.saturating_sub(14 + self.stage.chars().count()).max(2);
            top = format!("+-- zaku {} {} --+", "-".repeat(rule), self.stage);
            side = "|";
            blank = " ".repeat(inner);
            bottom = format!("+{}+", "-".repeat(width - 2));
        }
        let keys = self.footer();
        let mut lines = vec![top];
        for line in body.iter().take(height - 3) {
            lines.push(format!("{side} {} {side}", fit(line, inner)));
        }
        while lines.len() < height - 2 {
            lines.push(format!("{side} {blank} {side}"));
        }
        if self.colour {
            lines.push(format!(
                "{side} {DIM}{}{RESET} {side}",
                fit(&clip(&keys, inner as isize), inner)
            ));
        } else {
            lines.push(format!(
                "{side} {} {side}",
                fit(&clip(&keys, inner as isize), inner)
            ));
        }
        lines.push(bottom);
        lines
    }

    fn body(&self, width: usize, height: usize, compact: bool, intro: f64) -> Vec<String> {
        let dials = if compact {
            String::new()
        } else {
            self.dials(width)
        };
        let room = height - if dials.is_empty() { 0 } else { 1 };
        let mut lines: Vec<String> = Vec::new();
        if !dials.is_empty() {
            lines.push(dials);
        }
        if self.stage == "run" || self.stage == "done" {
            lines.extend(self.job_body(width, room, compact, intro));
        } else {
            lines.extend(self.list_body(width, room, compact, intro));
        }
        lines
    }

    fn list_body(&self, width: usize, height: usize, compact: bool, intro: f64) -> Vec<String> {
        let rows = self.rows();
        let extra = if self.stage == "runs" {
            self.runs_log(width, height)
        } else {
            Vec::new()
        };
        let base = height as isize - if compact { 6 } else { 9 } - extra.len() as isize;
        let room = base.max(1) as usize;
        let mut start = 0usize;
        if rows.len() > room {
            start = (self.cursor as isize - (room / 2) as isize)
                .max(0)
                .min((rows.len() - room) as isize) as usize;
        }
        let mut lines: Vec<String> = Vec::new();
        if !compact && height >= 20 && self.colour {
            for banner in banner_lines() {
                let pad = width.saturating_sub(banner.chars().count()) / 2;
                lines.push(format!(
                    "{}{}",
                    " ".repeat(pad),
                    gradient(&banner, 0.1 * intro, 1.0)
                ));
            }
        }
        lines.push(self.list_head(width, rows.len()));
        for (offset, row) in rows[start..(start + room).min(rows.len())]
            .iter()
            .enumerate()
        {
            lines.push(self.row_line(row, start + offset == self.cursor, width));
        }
        lines.extend(extra);
        if self.editing {
            lines.push(self.edit_line());
        }
        if !self.message.is_empty() {
            lines.push(clip(&self.message, width as isize));
        }
        lines.truncate((height as isize - 3).max(1) as usize);
        lines
    }

    fn runs_log(&self, width: usize, height: usize) -> Vec<String> {
        if height < 18 {
            return Vec::new();
        }
        let Some(row) = self.selected() else {
            return Vec::new();
        };
        if row.key.is_empty() {
            return Vec::new();
        }
        let Some(job) = self
            .job_rows
            .iter()
            .find(|item| str_or_empty(item.get("id")) == row.key)
        else {
            return Vec::new();
        };
        let lines: Vec<String> = job
            .get("log")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(text)
                    .filter(|line| !line.trim().is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let start = lines.len().saturating_sub(6);
        let shown: Vec<String> = lines[start..]
            .iter()
            .map(|line| clip(&format!("  {line}"), width as isize))
            .collect();
        if self.colour {
            shown
                .into_iter()
                .map(|line| format!("{DIM}{line}{RESET}"))
                .collect()
        } else {
            shown
        }
    }

    fn list_head(&self, width: usize, count: usize) -> String {
        let where_text = match self.stage.as_str() {
            "sources" => "what to run".to_string(),
            "actions" => format!("{} · {}", self.subject, self.target),
            "options" => format!("{} · {}", self.kind, self.target),
            "fixes" => format!(
                "fix sources · {} · {}",
                self.fix_source,
                if self.fix_game.is_empty() {
                    "no title yet"
                } else {
                    &self.fix_game
                }
            ),
            "runs" => "the queue".to_string(),
            _ => "the secrets a fetch needs".to_string(),
        };
        let tail = if count > 0 {
            format!("  {count} row(s)")
        } else {
            "  nothing here".to_string()
        };
        let keep = (width as isize - tail.chars().count() as isize).max(1) as usize;
        if self.colour {
            format!(
                "{BOLD}{}{RESET}{DIM}{tail}{RESET}",
                clip(&where_text, keep as isize)
            )
        } else {
            format!("{}{tail}", clip(&where_text, keep as isize))
        }
    }

    fn row_line(&self, row: &Row, chosen: bool, width: usize) -> String {
        let note = row.note.as_str();
        let detail = if !row.detail.is_empty() && width > 60 {
            row.detail.as_str()
        } else {
            ""
        };
        let keep: isize = width as isize
            - if note.is_empty() {
                0
            } else {
                note.chars().count() as isize + 2
            };
        let half = (width / 2).max(8) as isize;
        let label_width = keep.min(half).max(6);
        let mut text_value = clip(&row.label, label_width);
        let text_len = text_value.chars().count() as isize;
        if !detail.is_empty() && text_len + 2 < keep {
            text_value.push_str("  ");
            text_value.push_str(&clip(detail, keep - text_len - 2));
        }
        if !note.is_empty() {
            let used = text_value.chars().count() as isize;
            text_value.push_str("  ");
            text_value.push_str(&clip(note, (width as isize - used - 2).max(0)));
        }
        let marker = if chosen {
            if self.colour { "▌ " } else { "> " }
        } else {
            "  "
        };
        let line = clip(&format!("{marker}{text_value}"), width as isize);
        if chosen && self.colour {
            format!("{BOLD}{}{line}{RESET}", sgr(ramp_at(0.0), false))
        } else {
            line
        }
    }

    fn edit_line(&self) -> String {
        let shown = if self.mask {
            "•".repeat(self.edit.chars().count())
        } else {
            self.edit.clone()
        };
        if self.colour {
            format!("{} {shown}▏", gradient("  typing", 0.5, 1.0))
        } else {
            format!("  typing: {shown}▏")
        }
    }

    fn job_body(&self, width: usize, height: usize, compact: bool, intro: f64) -> Vec<String> {
        let live = &self.live;
        let state = str_or_empty(live.get("state"));
        let state = if state.is_empty() {
            "queued".to_string()
        } else {
            state
        };
        let fraction = float_of(live.get("fraction"));
        let done = int_of(live.get("done"));
        let total = int_of(live.get("total"));
        let rate = float_of(live.get("rate"));
        let eta = live.get("eta").cloned().unwrap_or(Value::Null);
        let bar_w = (width as isize - 24).clamp(8, 40) as usize;
        let live_title = str_or_empty(live.get("title"));
        let title = if live_title.is_empty() {
            format!("{} · {}", self.kind, self.target)
        } else {
            live_title
        };
        let mut lines = vec![
            clip(&title, width as isize),
            clip(&str_or_empty(live.get("phase")), width as isize),
            format!(
                "{} {:5.1}%",
                bar(fraction, bar_w, self.colour, 0.2 * intro),
                fraction * 100.0
            ),
        ];
        let sized = if total != 0 {
            format!("{}/{}", human(done), human(total))
        } else {
            human(done)
        };
        let mut tail = format!(
            "{sized}  {}  {}",
            human_rate(rate),
            duration(float_of(live.get("seconds")))
        );
        if truthy(&eta) {
            tail.push_str(&format!("  ETA {}", duration(float_of(Some(&eta)))));
        }
        lines.push(clip(&tail, width as isize));
        if self.stage == "done" {
            let verdict = match state.as_str() {
                "done" => "[ ok ]",
                "failed" => "[fail]",
                "cancelled" => "[stop]",
                _ => "",
            };
            let verdict = if verdict.is_empty() {
                format!("[{state}]")
            } else {
                verdict.to_string()
            };
            let detail = {
                let err = str_or_empty(live.get("error"));
                if err.is_empty() {
                    str_or_empty(live.get("result"))
                } else {
                    err
                }
            };
            lines.push(clip(&format!("{verdict} {detail}"), width as isize));
        }
        let tail_log = as_str_list(live.get("log"));
        let mut room = (height as isize - if compact { 6 } else { 12 }).max(1) as usize;
        if self.scroll {
            room = (height as isize - 4).max(1) as usize;
        }
        let start = tail_log.len().saturating_sub(room);
        for line in &tail_log[start..] {
            lines.push(clip(&format!("  {line}"), width as isize));
        }
        if !self.message.is_empty() {
            lines.push(clip(&self.message, width as isize));
        }
        lines.truncate((height as isize - 3).max(1) as usize);
        lines
    }
}

// ----------------------------------------------------------------- entrypoint

fn at_a_terminal() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

fn run(server: Arc<Server>, colour: bool) -> ExitCode {
    if !at_a_terminal() {
        crate::units::err_line(
            "zaku tui needs a terminal: stdin or stdout is redirected.\n`zaku tui --render-once` prints one frame instead, which is what\na pipe or a test can read.",
        );
        return ExitCode::from(2);
    }
    let mut app = App::new(server, colour, (100, 30));
    let epoch = Instant::now();
    let now = || epoch.elapsed().as_secs_f64();
    let mut terminal = Terminal::new(colour);
    terminal.enter();
    app.colour = terminal.colour;
    app.stage_since = now();
    let mut previous: Vec<String> = Vec::new();
    loop {
        let started = Instant::now();
        app.size = terminal.size();
        let key = terminal.read_key(stage_ms(&app.stage) as f64 / 1000.0);
        if !key.is_empty() {
            if app.on_key(&key) == Some("quit") {
                return ExitCode::SUCCESS;
            }
            app.stage_since = now();
        }
        app.poll();
        let frame = app.frame(now());
        if frame != previous {
            terminal.write(&frame);
            previous = frame;
        }
        let left = stage_ms(&app.stage) as f64 / 1000.0 - started.elapsed().as_secs_f64();
        if left > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(left));
        }
    }
}

/// `zaku tui ...`; `args` is everything after the command word.
pub fn main(args: &[String]) -> ExitCode {
    let mut out = String::new();
    let mut colour = true;
    let mut quiet = false;
    let mut render_once = false;
    let mut size = String::new();
    let mut view = String::new();
    let mut max_running: i64 = 0;
    let mut textual = false;
    let mut index = 0usize;
    while index < args.len() {
        let token = &args[index];
        if token == "-h" || token == "--help" {
            let text = crate::help_text::subcommand("tui").unwrap_or_default();
            crate::units::out_text(&text);
            return ExitCode::SUCCESS;
        }
        let (name, inline) = match token.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (token.clone(), None),
        };
        let mut take = |flag: &str| -> Result<String, ExitCode> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            index += 1;
            match args.get(index) {
                Some(v) => Ok(v.clone()),
                None => {
                    let code = crate::units::argument_error(
                        "tui",
                        &format!("argument {flag}: expected one argument"),
                    );
                    Err(code)
                }
            }
        };
        match name.as_str() {
            "--out" => match take("--out") {
                Ok(v) => out = v,
                Err(code) => return code,
            },
            "--no-colour" | "--no-color" => colour = false,
            "--json" => {}
            "--quiet" => quiet = true,
            "--textual" => textual = true,
            "--render-once" => render_once = true,
            "--size" => match take("--size") {
                Ok(v) => size = v,
                Err(code) => return code,
            },
            "--view" => match take("--view") {
                Ok(v) => {
                    if !v.is_empty() && !VIEWS.contains(&v.as_str()) {
                        return crate::units::argument_error(
                            "tui",
                            &format!(
                                "argument --view: invalid choice: '{}' (choose from '', 'sources', 'fixes', 'runs', 'creds')",
                                v
                            ),
                        );
                    }
                    view = v;
                }
                Err(code) => return code,
            },
            "--max-running" => match take("--max-running") {
                Ok(v) => match v.trim().parse::<i64>() {
                    Ok(n) => max_running = n,
                    Err(_) => {
                        return crate::units::argument_error(
                            "tui",
                            &format!("argument --max-running: invalid int value: '{v}'"),
                        );
                    }
                },
                Err(code) => return code,
            },
            other => {
                return crate::units::argument_error(
                    "tui",
                    &format!("unrecognized arguments: {other}"),
                );
            }
        }
        index += 1;
    }

    if textual {
        crate::units::err_line(
            "zaku tui: --textual needs the widget front end (zaku_textual), which the native port does not have; run without --textual",
        );
        return ExitCode::from(2);
    }
    if !quiet {
        crate::units::banner(false);
    }
    let mut resolved_size = (100usize, 30usize);
    if !size.is_empty() {
        let (width, height) = size.split_once('x').unwrap_or((&size, ""));
        let parsed = (width.trim().parse::<i64>(), height.trim().parse::<i64>());
        match parsed {
            (Ok(w), Ok(h)) => {
                resolved_size = (
                    (w.max(MIN_W as i64) as usize).max(MIN_W),
                    (h.max(MIN_H as i64) as usize).max(MIN_H),
                );
            }
            _ => {
                crate::units::err_line(&format!("--size wants COLSxROWS, not '{}'", size));
                return ExitCode::from(2);
            }
        }
    }
    let colour = colour
        && std::env::var_os("NO_COLOR")
            .map(|v| v.is_empty())
            .unwrap_or(true);
    let root = if out.is_empty() { None } else { Some(out) };
    let resolved = if max_running <= 0 {
        Server::default_max_running()
    } else {
        max_running as u32
    };
    let server = Arc::new(Server::new(String::new(), root, resolved));
    if !render_once {
        return run(server, colour);
    }
    let mut app = App::new(server, colour, resolved_size);
    if VIEWS.contains(&view.as_str()) {
        app.stage = view;
    }
    app.settle(3.0);
    let now = if app.colour { INTRO_SECONDS } else { 0.0 };
    for line in app.frame(now) {
        crate::units::out_line(&line);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::term::key_from;

    #[test]
    fn ramp_and_mix() {
        assert_eq!(ramp_at(0.0), GRADIENT[0]);
        assert_eq!(ramp_at(1.0), GRADIENT[0]);
        assert_eq!(mix((0, 0, 0), (255, 255, 255), 1.0), (255, 255, 255));
        assert_eq!(mix((0, 0, 0), (255, 255, 255), 2.0), (255, 255, 255));
        assert_eq!(mix((0, 0, 0), (255, 255, 255), -1.0), (0, 0, 0));
    }

    #[test]
    fn gradient_and_fit() {
        let painted = gradient("zaku", 0.0, 1.0);
        assert_eq!(painted.matches("\x1b[38;2;").count(), 4);
        assert!(painted.ends_with(RESET));
        assert_eq!(visible(&painted), "zaku");
        assert_eq!(gradient("", 0.0, 1.0), "");
        assert_eq!(visible(&fit(&painted, 10)).chars().count(), 10);
        assert_eq!(fit("ab", 5), "ab   ");
    }

    #[test]
    fn clip_never_exceeds_width() {
        assert_eq!(clip("abcdef", 4).chars().count(), 4);
        assert!(clip("abcdef", 4).ends_with('…'));
        assert_eq!(clip("abc", 3), "abc");
        assert_eq!(clip("abc", 0), "");
    }

    #[test]
    fn bar_fills_only_at_one() {
        assert_eq!(bar(1.0, 10, false, 0.0), "#".repeat(10));
        assert_eq!(bar(0.999, 10, false, 0.0).matches('#').count(), 9);
        assert!(!bar(0.0, 10, false, 0.0).contains('#'));
        assert_eq!(bar(0.5, 0, false, 0.0).chars().count(), 1);
        assert_eq!(visible(&bar(0.5, 4, true, 0.0)), "██░░");
    }

    #[test]
    fn wordmark_is_five_equal_rows() {
        let lines = banner_lines();
        assert_eq!(lines.len(), 5);
        let first = lines[0].chars().count();
        assert!(lines.iter().all(|line| line.chars().count() == first));
    }

    #[test]
    fn keys_map_every_encoding() {
        assert_eq!(key_from("\r"), "enter");
        assert_eq!(key_from("\x1b"), "esc");
        assert_eq!(key_from(" "), "space");
        assert_eq!(key_from("\x7f"), "backspace");
        assert_eq!(key_from("\x03"), "ctrl-c");
        assert_eq!(key_from("\x00H"), "up");
        assert_eq!(key_from("\u{e0}P"), "down");
        assert_eq!(key_from("\x1b[A"), "up");
        assert_eq!(key_from("\x1b[C"), "right");
        assert_eq!(key_from("q"), "q");
        assert_eq!(key_from("\x00Z"), "");
    }

    #[test]
    fn numbers_read_like_parallel() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(1024), "1.00 KiB");
        assert_eq!(human(1536), "1.50 KiB");
        assert_eq!(human_rate(0.0), "-");
        assert_eq!(human_rate(512.0), "512 B/s");
        assert_eq!(human_rate(2048.0), "2.00 KiB/s");
        assert_eq!(duration(5.0), "5s");
        assert_eq!(duration(65.0), "1m05s");
        assert_eq!(duration(3660.0), "1h01m");
    }

    #[test]
    fn auto_starts_with_the_emulator_and_others_do_not() {
        assert_eq!(
            default_options("auto").get("api_emulator"),
            Some(&Value::Bool(true))
        );
        assert!(default_options("scan").is_empty());
    }

    #[test]
    fn option_rows_list_flags_then_values() {
        let chosen = default_options("auto");
        let rows = option_rows("auto", &chosen, &HashMap::new());
        assert_eq!(rows[0].key, "allow_in_steam_library");
        assert_eq!(rows[0].note, "off");
        assert_eq!(rows[1].key, "api_emulator");
        assert_eq!(rows[1].note, "on");
        let out = rows.iter().find(|row| row.key == "out").unwrap();
        assert_eq!(out.detail, "the server's root");
        assert_eq!(out.note, "");
        assert!(out.toggle.is_none());
        let mut hints = HashMap::new();
        hints.insert("os", "windows|linux".to_string());
        let rows = option_rows("auto", &chosen, &hints);
        assert_eq!(
            rows.iter().find(|row| row.key == "os").unwrap().detail,
            "windows|linux"
        );
    }

    #[test]
    fn fix_panel_rows() {
        let rows = fixes_menu("", "ryuu", r"D:\Games", None, "");
        let keys: Vec<&str> = rows.iter().map(|row| row.key.as_str()).collect();
        assert_eq!(keys[0], "game");
        assert_eq!(keys[1], "out");
        assert_eq!(rows[1].detail, r"D:\Games");
        assert!(keys.contains(&"source:ryuu"));
        assert!(keys.contains(&"request:update"));
        assert!(keys.contains(&"lookup"));
        let rows = fixes_menu("730", "lua", "", Some(&json!({"fixes": []})), "");
        assert!(!rows.iter().any(|row| row.key.starts_with("request:")));
        assert_eq!(rows.last().unwrap().label, "(no entry for this title)");
    }

    #[test]
    fn rows_and_frames_stay_inside_the_size() {
        let server = Arc::new(Server::new(String::new(), None, 2));
        let row = Row::new(
            "k",
            "a very long label that keeps going and going",
            "detail text here",
            "a note that is also far too long to fit",
        );
        let app = App::new(Arc::clone(&server), false, (40, 10));
        for width in [34usize, 40, 52, 80, 120] {
            for chosen in [false, true] {
                let line = app.row_line(&row, chosen, width);
                assert!(visible(&line).chars().count() <= width);
            }
        }
        for (w, h) in [
            (34usize, 8usize),
            (40, 10),
            (52, 14),
            (60, 20),
            (80, 24),
            (120, 40),
        ] {
            let mut app = App::new(Arc::clone(&server), false, (w, h));
            for stage in ["sources", "fixes", "runs", "creds"] {
                app.stage = stage.to_string();
                app.cursor = 0;
                let lines = app.frame(0.0);
                assert_eq!(lines.len(), h, "{w}x{h} {stage}");
                let compact = w < COMPACT_W || h < COMPACT_H;
                for line in &lines {
                    let got = visible(line).chars().count();
                    assert!(got <= w, "{w}x{h} {stage}: {line:?}");
                    if !compact {
                        assert_eq!(got, w, "{w}x{h} {stage}: {line:?}");
                    }
                }
            }
        }
    }
}
