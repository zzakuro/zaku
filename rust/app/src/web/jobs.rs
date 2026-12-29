//! Jobs: the queue behind `/api/jobs`, matching `jobs.py` and the job shape
//! `zaku_webapp.py` starts. A job runs the CLI front door as a child process
//! with the argv `Server._argv` synthesises, and its state, log and progress
//! are kept here for the list, detail, cancel and event routes.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::units::common::no_window;

const QUEUED: &str = "queued";
const RUNNING: &str = "running";
const DONE: &str = "done";
const FAILED: &str = "failed";
const CANCELLED: &str = "cancelled";

const MAX_LOG_LINES: usize = 500;
const LOG_TAIL_LINES: usize = 80;
const EXIT_NEEDS_ATTENTION: i32 = 1;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Phase ladders from `jobs.py`. `*` matches any run of characters.
const PHASE_TABLE: &[(&str, f64, &str)] = &[
    ("building the plan", 0.03, "download"),
    ("scanning", 0.05, "download"),
    ("fetching the package", 0.06, "download"),
    ("resolving depot keys", 0.10, "download"),
    ("asking Steam for depot keys", 0.12, "download"),
    ("would download", 0.14, "download"),
    ("downloading * depot(s)", 0.18, "download"),
    ("depot * (*)", 0.88, "download"),
    ("verifying", 0.90, "download"),
    ("app_update", 0.94, "download"),
    ("* depot(s) on *", 0.96, "download"),
    ("done", 1.0, "download"),
    ("fixing", 0.02, "fix"),
    ("checking for another patcher", 0.04, "fix"),
    ("detecting what needs fixing", 0.12, "fix"),
    ("checking the engines", 0.20, "fix"),
    ("unpacking *", 0.30, "fix"),
    ("removing SteamStub by proxy", 0.34, "fix"),
    ("re-detecting", 0.62, "fix"),
    ("applying gbe_fork", 0.72, "fix"),
    ("deploying the proxy", 0.90, "fix"),
    ("restoring", 0.92, "fix"),
    ("* for appid *", 0.94, "fix"),
    ("dry run: no zip was written", 0.96, "fix"),
];

/// One declared phase. Returns `(index, at, ladder)` of the matching entry.
fn match_phase(phase: &str) -> Option<(&'static str, f64, &'static str)> {
    if let Some(found) = PHASE_TABLE.iter().find(|(name, _, _)| *name == phase) {
        return Some((found.0, found.1, found.2));
    }
    let mut candidates: Vec<&(&str, f64, &str)> = PHASE_TABLE
        .iter()
        .filter(|(name, _, _)| name.contains('*'))
        .collect();
    candidates.sort_by_key(|(name, _, _)| (name.matches('*').count(), -(name.len() as i64)));
    for (name, at, ladder) in candidates {
        if glob_match(name, phase) {
            return Some((name, *at, *ladder));
        }
    }
    None
}

fn glob_match(pattern: &str, text: &str) -> bool {
    // fnmatchcase-style `*` matching, enough for the ladder patterns.
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut rest = text;
    if let Some(first) = parts.first()
        && !first.is_empty()
    {
        let Some(stripped) = rest.strip_prefix(first) else {
            return false;
        };
        rest = stripped;
    }
    for part in &parts[1..parts.len() - 1] {
        if part.is_empty() {
            continue;
        }
        let Some(pos) = rest.find(part) else {
            return false;
        };
        rest = &rest[pos + part.len()..];
    }
    if let Some(last) = parts.last()
        && !last.is_empty()
    {
        return rest.ends_with(last);
    }
    true
}

fn phase_at(phase: &str) -> f64 {
    match_phase(phase).map(|(_, at, _)| at).unwrap_or(0.04)
}

fn phase_span(phase: &str) -> f64 {
    let Some((name, at, _)) = match_phase(phase) else {
        return 0.0;
    };
    let Some(index) = PHASE_TABLE.iter().position(|(n, _, _)| *n == name) else {
        return 0.0;
    };
    let next = PHASE_TABLE
        .get(index + 1)
        .map(|(_, at, _)| *at)
        .unwrap_or(1.0);
    (next - at).max(0.0)
}

fn ladder_of(phase: &str) -> Option<&'static str> {
    if phase == "patching" {
        return Some("fix");
    }
    match_phase(phase).map(|(_, _, ladder)| ladder)
}

fn round_to(value: f64, places: i32) -> f64 {
    let factor = 10_f64.powi(places);
    (value * factor).round() / factor
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn new_id() -> String {
    let count = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let mut mixed = nanos ^ count.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ pid.rotate_left(17);
    mixed ^= mixed >> 33;
    mixed = mixed.wrapping_mul(0xff51_afd7_ed55_8ccd);
    mixed ^= mixed >> 33;
    format!("{:012x}", mixed & 0xffff_ffff_ffff)
}

struct JobData {
    state: String,
    phase: String,
    done: i64,
    total: i64,
    started: f64,
    finished: f64,
    error: String,
    result: String,
    log: Vec<String>,
}

pub struct Job {
    pub id: String,
    pub index: i64,
    pub title: String,
    pub appid: i64,
    cancel: AtomicBool,
    pid: AtomicU64,
    data: Mutex<JobData>,
}

impl Job {
    fn new(index: i64, title: String, appid: i64) -> Arc<Self> {
        Arc::new(Self {
            id: new_id(),
            index,
            title,
            appid,
            cancel: AtomicBool::new(false),
            pid: AtomicU64::new(0),
            data: Mutex::new(JobData {
                state: QUEUED.to_string(),
                phase: String::new(),
                done: 0,
                total: 0,
                started: 0.0,
                finished: 0.0,
                error: String::new(),
                result: String::new(),
                log: Vec::new(),
            }),
        })
    }

    fn append(&self, line: &str) {
        if let Ok(mut data) = self.data.lock() {
            data.log.push(line.to_string());
            if data.log.len() > MAX_LOG_LINES {
                let drop = data.log.len() / 2;
                data.log.drain(0..drop);
            }
        }
    }

    fn state_name(&self) -> String {
        self.data
            .lock()
            .map(|d| d.state.clone())
            .unwrap_or_else(|_| CANCELLED.to_string())
    }

    fn is_terminal(&self) -> bool {
        matches!(self.state_name().as_str(), DONE | FAILED | CANCELLED)
    }

    fn set_state(&self, state: &str) {
        if let Ok(mut data) = self.data.lock() {
            data.state = state.to_string();
        }
    }

    fn seconds(&self, data: &JobData) -> f64 {
        if data.started == 0.0 {
            return 0.0;
        }
        (if data.finished != 0.0 {
            data.finished
        } else {
            now_secs()
        }) - data.started
    }

    fn rate(&self, data: &JobData) -> f64 {
        data.done as f64 / self.seconds(data).max(0.001)
    }

    fn fraction(&self, data: &JobData) -> f64 {
        if data.state == DONE {
            return 1.0;
        }
        if data.total != 0 && data.done != 0 && ladder_of(&data.phase) == Some("download") {
            let low = phase_at(&data.phase);
            let span = phase_span(&data.phase);
            let share = (data.done as f64 / data.total as f64).clamp(0.0, 1.0);
            return round_to((low + span * share).min(0.99), 4);
        }
        let mut base = phase_at(&data.phase);
        if data.state == CANCELLED || data.state == FAILED {
            return round_to(base.min(0.99), 4);
        }
        if base == 0.0 && data.state == RUNNING {
            base = 0.04;
        }
        round_to(base.min(0.99), 4)
    }

    pub fn to_dict(&self) -> Value {
        let Ok(data) = self.data.lock() else {
            return json!({"id": self.id});
        };
        let seconds = self.seconds(&data);
        let rate = self.rate(&data);
        let eta = if matches!(data.state.as_str(), DONE | FAILED | CANCELLED) {
            Some(0.0)
        } else {
            let left = data.total - data.done;
            if left <= 0 {
                Some(0.0)
            } else if rate > 0.0 {
                Some(left as f64 / rate)
            } else {
                None
            }
        };
        let tail_start = data.log.len().saturating_sub(LOG_TAIL_LINES);
        let mut out = Map::new();
        out.insert("id".into(), Value::String(self.id.clone()));
        out.insert("index".into(), json!(self.index));
        out.insert("title".into(), Value::String(self.title.clone()));
        out.insert("appid".into(), json!(self.appid));
        out.insert("state".into(), Value::String(data.state.clone()));
        out.insert("phase".into(), Value::String(data.phase.clone()));
        out.insert("done".into(), json!(data.done));
        out.insert("total".into(), json!(data.total));
        out.insert("rate".into(), json!(round_to(rate, 1)));
        out.insert(
            "eta".into(),
            match eta {
                Some(value) => json!(round_to(value, 1)),
                None => Value::Null,
            },
        );
        out.insert("fraction".into(), json!(self.fraction(&data)));
        out.insert("seconds".into(), json!(round_to(seconds, 1)));
        out.insert("error".into(), Value::String(data.error.clone()));
        out.insert("result".into(), Value::String(data.result.clone()));
        out.insert(
            "log".into(),
            Value::Array(
                data.log[tail_start..]
                    .iter()
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
        out.insert(
            "cancellable".into(),
            Value::Bool(matches!(data.state.as_str(), QUEUED | RUNNING)),
        );
        Value::Object(out)
    }

    fn kill_child(&self) {
        let pid = self.pid.load(Ordering::SeqCst);
        if pid == 0 {
            return;
        }
        #[cfg(windows)]
        {
            let _ = no_window(Command::new("taskkill"))
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(not(windows))]
        {
            let _ = Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

struct ManagerInner {
    order: Vec<Arc<Job>>,
    running: u32,
}

pub struct Manager {
    max_running: u32,
    inner: Mutex<ManagerInner>,
}

impl Manager {
    pub fn new(max_running: u32) -> Arc<Self> {
        Arc::new(Self {
            max_running: max_running.max(1),
            inner: Mutex::new(ManagerInner {
                order: Vec::new(),
                running: 0,
            }),
        })
    }

    pub fn all(&self) -> Vec<Value> {
        let Ok(inner) = self.inner.lock() else {
            return Vec::new();
        };
        inner.order.iter().map(|job| job.to_dict()).collect()
    }

    pub fn get(&self, id: &str) -> Option<Arc<Job>> {
        let inner = self.inner.lock().ok()?;
        inner.order.iter().find(|job| job.id == id).map(Arc::clone)
    }

    pub fn active_counts(&self) -> (u32, u32, f64) {
        let Ok(inner) = self.inner.lock() else {
            return (0, 0, 0.0);
        };
        let mut running = 0u32;
        let mut queued = 0u32;
        let mut rate = 0.0f64;
        for job in &inner.order {
            let Ok(data) = job.data.lock() else {
                continue;
            };
            match data.state.as_str() {
                RUNNING => {
                    running += 1;
                    rate += job.rate(&data);
                }
                QUEUED => queued += 1,
                _ => {}
            }
        }
        (running, queued, round_to(rate, 1))
    }

    pub fn cancel(&self, id: &str) -> bool {
        let Some(job) = self.get(id) else {
            return false;
        };
        let state = job.state_name();
        if state != QUEUED && state != RUNNING {
            return false;
        }
        job.cancel.store(true, Ordering::SeqCst);
        if state == RUNNING {
            job.kill_child();
        }
        true
    }

    pub fn clear_finished(&self) -> usize {
        let Ok(mut inner) = self.inner.lock() else {
            return 0;
        };
        let before = inner.order.len();
        inner.order.retain(|job| !job.is_terminal());
        before - inner.order.len()
    }

    /// Queue one job and start its worker thread.
    pub fn submit(
        self: &Arc<Self>,
        title: String,
        kind: String,
        argv: Vec<String>,
        appid: i64,
    ) -> Arc<Job> {
        let job = Job::new(0, title, appid);
        if let Ok(mut inner) = self.inner.lock() {
            inner.order.push(Arc::clone(&job));
        }
        let manager = Arc::clone(self);
        let worker_job = Arc::clone(&job);
        std::thread::spawn(move || {
            manager.run_job(worker_job, kind, argv);
        });
        job
    }

    fn run_job(self: &Arc<Self>, job: Arc<Job>, kind: String, argv: Vec<String>) {
        // Wait for a slot, polling so a cancel while queued is noticed.
        loop {
            if job.cancel.load(Ordering::SeqCst) {
                job.set_state(CANCELLED);
                job.append("stopped before it started");
                return;
            }
            if let Ok(mut inner) = self.inner.lock()
                && inner.running < self.max_running
            {
                inner.running += 1;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if job.cancel.load(Ordering::SeqCst) {
            self.release_slot();
            job.set_state(CANCELLED);
            job.append("stopped before it started");
            return;
        }
        {
            if let Ok(mut data) = job.data.lock() {
                data.state = RUNNING.to_string();
                data.started = now_secs();
                data.phase = format!("{kind} running");
            }
            job.append(&format!("== {kind} running =="));
        }

        let exe = match std::env::current_exe() {
            Ok(path) => path,
            Err(err) => {
                self.finish_failed(&job, &format!("{kind} exited 2"), &err.to_string());
                return;
            }
        };
        // SPAWNS: runs this zaku binary again for a CLI job
        let mut command = no_window(Command::new(exe));
        command
            .args(&argv)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                self.finish_failed(&job, &format!("{kind} exited 2"), &err.to_string());
                return;
            }
        };
        job.pid.store(child.id() as u64, Ordering::SeqCst);

        let mut readers = Vec::new();
        if let Some(out) = child.stdout.take() {
            let handle = Arc::clone(&job);
            readers.push(std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    handle.append(&line);
                }
            }));
        }
        if let Some(err) = child.stderr.take() {
            let handle = Arc::clone(&job);
            readers.push(std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    handle.append(&line);
                }
            }));
        }

        let status = child.wait();
        for reader in readers {
            let _ = reader.join();
        }
        job.pid.store(0, Ordering::SeqCst);

        let cancelled = job.cancel.load(Ordering::SeqCst);
        if cancelled {
            let finish = |data: &mut JobData| {
                data.state = CANCELLED.to_string();
                data.finished = now_secs();
            };
            if let Ok(mut data) = job.data.lock() {
                finish(&mut data);
            }
            job.append("stopped");
        } else {
            let code = status.as_ref().ok().and_then(|s| s.code()).unwrap_or(2);
            if code == 0 {
                if let Ok(mut data) = job.data.lock() {
                    data.state = DONE.to_string();
                    data.finished = now_secs();
                }
            } else {
                let mut message = format!("{kind} exited {code}");
                if code == EXIT_NEEDS_ATTENTION {
                    message.push_str(&format!(
                        " ({EXIT_NEEDS_ATTENTION}: something needs attention)"
                    ));
                }
                self.finish_failed(&job, &message, "");
            }
        }
        self.release_slot();
    }

    fn finish_failed(&self, job: &Arc<Job>, message: &str, extra: &str) {
        if let Ok(mut data) = job.data.lock() {
            data.state = FAILED.to_string();
            data.error = message.to_string();
            data.finished = now_secs();
        }
        job.append(message);
        if !extra.is_empty() {
            job.append(extra);
        }
    }

    fn release_slot(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.running = inner.running.saturating_sub(1);
        }
    }
}

// -- argv synthesis (`Server._argv`) ---------------------------------------

struct KindSpec {
    verb: &'static str,
    target_flag: Option<&'static str>,
    flags: &'static [(&'static str, &'static str)],
    value_flags: &'static [(&'static str, &'static str)],
    download: bool,
}

const SPECS: &[(&str, KindSpec)] = &[
    (
        "archive",
        KindSpec {
            verb: "archive",
            target_flag: None,
            flags: &[("dry_run", "--dry-run"), ("tools_list", "--tools")],
            value_flags: &[
                ("zip_path", "--zip"),
                ("format", "--format"),
                ("tag", "--tag"),
                ("extras", "--add"),
            ],
            download: false,
        },
    ),
    (
        "auto",
        KindSpec {
            verb: "auto",
            target_flag: None,
            flags: &[
                ("api_emulator", "--api-emulator"),
                ("steamless", "--steamless"),
                ("game_fixes", "--game-fixes"),
                ("dry_run", "--dry-run"),
                ("include_language", "--include-language"),
                ("allow_in_steam_library", "--allow-in-steam-library"),
            ],
            value_flags: &[
                ("os", "--os"),
                ("branch", "--branch"),
                ("provider", "--provider"),
                ("out", "--out"),
            ],
            download: true,
        },
    ),
    (
        "crack",
        KindSpec {
            verb: "crack",
            target_flag: None,
            flags: &[("dry_run", "--dry-run")],
            value_flags: &[("zip_path", "--zip")],
            download: false,
        },
    ),
    (
        "fix",
        KindSpec {
            verb: "fix",
            target_flag: None,
            flags: &[
                ("api_emulator", "--api-emulator"),
                ("no_steamless", "--no-steamless"),
                ("restore", "--restore"),
                ("dry_run", "--dry-run"),
                ("force", "--force"),
            ],
            value_flags: &[("appid", "--appid")],
            download: false,
        },
    ),
    (
        "fixapply",
        KindSpec {
            verb: "fixapply",
            target_flag: None,
            flags: &[("dry_run", "--dry-run"), ("force", "--force")],
            value_flags: &[
                ("from", "--from"),
                ("fix_id", "--fix-id"),
                ("fix_title", "--title"),
                ("appid", "--appid"),
            ],
            download: false,
        },
    ),
    (
        "fixes",
        KindSpec {
            verb: "fixes",
            target_flag: None,
            flags: &[
                ("ryuu", "--ryuu"),
                ("hvauto", "--hvauto"),
                ("crakfiles", "--crakfiles"),
                ("dry_run", "--dry-run"),
                ("fetch", "--fetch"),
            ],
            value_flags: &[("out", "--out"), ("slot", "--slot")],
            download: true,
        },
    ),
    (
        "getraw",
        KindSpec {
            verb: "getraw",
            target_flag: Some("--depot"),
            flags: &[("dry_run", "--dry-run"), ("keep_going", "--keep-going")],
            value_flags: &[
                ("out", "--out"),
                ("app_id", "--app-id"),
                ("depotkey", "--depotkey"),
                ("keys_file", "--keys-file"),
            ],
            download: true,
        },
    ),
    (
        "luatools",
        KindSpec {
            verb: "luatools",
            target_flag: None,
            flags: &[("validate", "--validate"), ("dry_run", "--dry-run")],
            value_flags: &[("out", "--out")],
            download: true,
        },
    ),
    (
        "scan",
        KindSpec {
            verb: "scan",
            target_flag: None,
            flags: &[("json", "--json"), ("quiet", "--quiet")],
            value_flags: &[],
            download: false,
        },
    ),
    (
        "upload",
        KindSpec {
            verb: "upload",
            target_flag: None,
            flags: &[("dry_run", "--dry-run")],
            value_flags: &[("to", "--to")],
            download: false,
        },
    ),
    (
        "verify",
        KindSpec {
            verb: "verify",
            target_flag: None,
            flags: &[("validate", "--validate"), ("dry_run", "--dry-run")],
            value_flags: &[("out", "--out")],
            download: true,
        },
    ),
];

pub const KINDS: &[&str] = &[
    "archive", "auto", "crack", "fix", "fixapply", "fixes", "getraw", "luatools", "scan", "upload",
    "verify",
];

fn spec(kind: &str) -> Option<&'static KindSpec> {
    SPECS
        .iter()
        .find(|(name, _)| *name == kind)
        .map(|(_, spec)| spec)
}

fn falsy(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) == 0.0,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
    }
}

fn py_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => "None".to_string(),
        other => other.to_string(),
    }
}

/// `Server._argv`: build the CLI arguments for one run.
pub fn build_argv(
    kind: &str,
    target: &str,
    options: &Value,
    root: &str,
) -> Result<Vec<String>, String> {
    let Some(spec) = spec(kind) else {
        return Err(format!("unknown kind {kind}"));
    };
    let mut argv: Vec<String> = Vec::new();
    argv.push(spec.verb.to_string());
    if let Some(flag) = spec.target_flag {
        argv.push(flag.to_string());
        argv.push(target.to_string());
    } else {
        argv.push(target.to_string());
    }
    if let Some(map) = options.as_object() {
        for (key, value) in map {
            if let Some((_, flag)) = spec.flags.iter().find(|(k, _)| *k == key) {
                if !falsy(value) {
                    argv.push((*flag).to_string());
                }
                continue;
            }
            let Some((_, flag)) = spec.value_flags.iter().find(|(k, _)| *k == key) else {
                continue;
            };
            if let Some(items) = value.as_array() {
                for item in items {
                    if !falsy(item) {
                        argv.push((*flag).to_string());
                        argv.push(py_str(item));
                    }
                }
                continue;
            }
            if !falsy(value) {
                argv.push((*flag).to_string());
                argv.push(py_str(value));
            }
        }
    }
    if spec.download && !argv.iter().any(|a| a == "--out") {
        argv.push("--out".to_string());
        argv.push(root.to_string());
    }
    Ok(argv)
}

/// Python `Path(target).name or target`.
pub fn target_name(target: &str) -> String {
    let trimmed = target.trim_end_matches(['/', '\\']);
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or("").to_string();
    if name.is_empty() {
        target.to_string()
    } else {
        name
    }
}

/// The `name` and `appid` a started job carries (`Server.start`).
pub fn job_identity(kind: &str, target: &str, options: &Value) -> Result<(String, i64), String> {
    if kind == "getraw" {
        let raw = options.get("app_id").cloned().unwrap_or(Value::Null);
        let text = if falsy(&raw) {
            String::new()
        } else {
            py_str(&raw)
        };
        let name = if text.is_empty() {
            "raw".to_string()
        } else {
            text.clone()
        };
        let appid = if text.is_empty() {
            0
        } else {
            text.trim().parse::<i64>().map_err(|_| {
                format!("not a usable request: invalid literal for int() with base 10: '{text}'")
            })?
        };
        Ok((name, appid))
    } else {
        Ok((target_name(target), 0))
    }
}
