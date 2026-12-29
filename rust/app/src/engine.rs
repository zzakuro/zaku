//! The `FetchHost` adapter: connects `fetch-rs` orchestration to the ports in
//! the other crates. `engine/glue.rs` holds the pure helpers; this file holds
//! the host state and the I/O the trait methods do.

pub mod glue;

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use fetch_rs::port::{
    Census, DepotReport, DepotRequest, FetchHost, KeyView, Options, Outcome, PackageInfo, PlanView,
};
use serde_json::{Value, json};
use steamcmd_rs::port::{AppInfoOptions, Credentials, SteamCmdError};

static ENGINE_QUIET: AtomicBool = AtomicBool::new(false);

fn steamcmd_log(message: &str) {
    crate::units::common::note(ENGINE_QUIET.load(Ordering::SeqCst), message);
}

/// The `Depot` shape `depotdownloader.download_depot` reads off its argument.
fn depot_value(depot_id: i64, manifest_id: i64, role: &str) -> Value {
    json!({
        "$object": "Depot",
        "attrs": {
            "depot_id": depot_id,
            "manifest_id": manifest_id,
            "name": role,
            "oslist": "",
            "branch": "",
            "index": 0,
            "language": "",
            "content_below_threshold": false,
        }
    })
}

/// `depotdownloader.STUCK_TIMEOUT` seconds, formatted as Python `:g` does.
const STUCK_TIMEOUT: &str = "120";

/// Port of `_tail_reason` (`fetch.py:1672`).
fn tail_reason(tail: &str) -> String {
    for line in tail.lines().rev() {
        let stripped = line.trim();
        if !stripped.is_empty() {
            return stripped.chars().take(200).collect();
        }
    }
    "the downloader exited non-zero with no message".to_string()
}

/// The manifest's own date out of `manifest_dates`' `$dict` pairs.
fn built_date(lines: &[String], manifest_id: i64) -> String {
    let Ok(value) = depotdownloader_rs::port::manifest_dates(lines.to_vec()) else {
        return String::new();
    };
    let Some(items) = value.get("$dict").and_then(Value::as_array) else {
        return String::new();
    };
    let wanted = manifest_id.to_string();
    for pair in items {
        let Some(item) = pair.as_array() else {
            continue;
        };
        if item.len() == 2
            && let Some(text) = item[1].as_str()
        {
            let key_matches = match &item[0] {
                Value::Number(n) => n.to_string() == wanted,
                Value::String(s) => s == &wanted,
                _ => false,
            };
            if key_matches {
                return text.to_string();
            }
        }
    }
    String::new()
}

fn value_text(path: &Path) -> Value {
    Value::String(path.to_string_lossy().into_owned())
}

fn int_of(value: &Value) -> i64 {
    match value {
        Value::Number(n) => n.as_i64().unwrap_or(0),
        Value::String(s) => s.parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

/// `_fetch_package`: a path-like provider spec is a local package; a name is a
/// provider from `provider.get`.
fn local_spec(spec: &str) -> bool {
    spec.starts_with(['.', '/', '~'])
        || spec.starts_with("C:")
        || spec.ends_with(".zip")
        || spec.ends_with(".lua")
        || spec.ends_with(".manifest")
}

pub struct Host {
    /// Depots whose last attempt stalled; the next attempt forces `-validate`.
    stuck: HashSet<i64>,
    quiet: bool,
    steamcmd: String,
    steam_home: String,
    creds: Credentials,
    /// The parsed lua of the package last fetched, for the key step in `run_one`.
    parsed: Option<Value>,
    /// Sidecars, notes and parsed lua the planner reads.
    inputs: glue::PlanInputs,
}

impl Default for Host {
    fn default() -> Self {
        Self::new()
    }
}

impl Host {
    pub fn new() -> Self {
        Self {
            stuck: HashSet::new(),
            quiet: false,
            steamcmd: String::new(),
            steam_home: String::new(),
            creds: Credentials::anonymous_credentials(),
            parsed: None,
            inputs: glue::PlanInputs::default(),
        }
    }

    /// The per-command settings the host needs beyond `fetch.Options`:
    /// `--quiet`, `--steamcmd`, `--steam-home`, `--username`, `--password`.
    pub fn with_cli(
        mut self,
        quiet: bool,
        steamcmd: &str,
        steam_home: &str,
        username: &str,
        password: &str,
    ) -> Self {
        self.quiet = quiet;
        self.steamcmd = steamcmd.trim().to_string();
        self.steam_home = steam_home.trim().to_string();
        ENGINE_QUIET.store(quiet, Ordering::SeqCst);
        steamcmd_rs::port::set_logger(steamcmd_log);
        if username.trim().is_empty() {
            self.creds = Credentials::read("", "", "");
        } else {
            self.creds = Credentials::read(username.trim(), password, "");
        }
        self
    }
}

impl FetchHost for Host {
    fn fetch_package(&mut self, appid: i64, options: &Options) -> Result<PackageInfo, String> {
        let raw_spec = options.provider.clone();
        let spec = raw_spec.trim().to_string();
        let mut package = if local_spec(&raw_spec) {
            let source = crate::units::common::expand_user(&spec);
            match provider_rs::fetch::Local::new(&spec).fetch(appid, None)? {
                Some(package) => package,
                None => {
                    if !Path::new(&source).exists() {
                        crate::units::common::warn(&format!("{source} does not exist"));
                    }
                    let message = format!(
                        "{spec} holds nothing usable for app {appid}. It needs a <appid>.lua, or a <depot>_<manifest>.manifest named for a build of this app. `zaku describe <path>` reads either one without downloading anything, and says which app it thinks it is."
                    );
                    crate::units::common::error(&format!("app {appid}: {message}"));
                    return Err(message);
                }
            }
        } else {
            let instance = match provider_rs::port::get(if spec.is_empty() {
                None
            } else {
                Some(spec.clone())
            }) {
                Ok(instance) => instance,
                Err(message) => {
                    crate::units::common::error(&format!("app {appid}: {message}"));
                    return Err(message);
                }
            };
            let label = match &instance {
                provider_rs::port::ProviderInstance::Ryuu { .. } => "ryuu",
                provider_rs::port::ProviderInstance::Hubcap { .. } => "hubcap",
                provider_rs::port::ProviderInstance::Local => "local",
            };
            let fetched = match provider_rs::fetch::fetch(&spec, appid, &options.branch, None) {
                Ok(fetched) => fetched,
                Err(message) => {
                    crate::units::common::error(&format!("app {appid}: {message}"));
                    return Err(message);
                }
            };
            match fetched {
                Some(package) => package,
                None => {
                    if label == "local" {
                        let source = crate::units::common::expand_user(&appid.to_string());
                        if !Path::new(&source).exists() {
                            crate::units::common::warn(&format!("{source} does not exist"));
                        }
                    }
                    let message = format!(
                        "{label} did not return a package for {appid}. A local directory works too: --provider ./path/to/package"
                    );
                    crate::units::common::error(&format!("app {appid}: {message}"));
                    return Err(message);
                }
            }
        };
        let sidecars = package.depot_manifests();
        let package_manifests = sidecars.clone();
        let package_notes = package.notes.clone();
        let parsed = match &package.lua {
            Some(path) => luatools_rs::port::read_lua(
                Value::String(path.to_string_lossy().into_owned()),
                appid,
            )?,
            None => luatools_rs::port::parse_lua(String::new(), Some(String::new()), appid)?,
        };
        self.parsed = Some(parsed.clone());
        self.inputs = glue::PlanInputs {
            parsed,
            sidecars,
            notes: package.notes.clone(),
        };
        Ok(PackageInfo {
            appid: package.appid,
            name: package.name,
            source: package.source,
            lua: package.lua,
            manifests: package.manifests,
            depot_manifests: package_manifests,
            keys_file: package.keys_file,
            notes: package_notes,
            warnings: package.warnings,
            workdir: package.workdir,
        })
    }

    fn app_info(&mut self, appid: i64) -> Result<Option<Value>, String> {
        let home = if self.steam_home.is_empty() {
            crate::units::common::norm_path(&steamcmd_rs::port::install_dir().to_string_lossy())
        } else {
            self.steam_home.clone()
        };
        let exe = if self.steamcmd.is_empty() {
            None
        } else {
            Some(std::path::PathBuf::from(crate::units::common::expand_user(
                &self.steamcmd,
            )))
        };
        let options = AppInfoOptions {
            creds: Some(&self.creds),
            exe: exe.as_deref(),
            home: &home,
            runner: None,
        };
        match steamcmd_rs::port::app_info_print(appid, options) {
            Ok(info) => Ok(Some(info)),
            Err(SteamCmdError::Missing(message)) => Err(message),
            Err(other) => Err(other.message().to_string()),
        }
    }

    fn build_plan(
        &mut self,
        package: &PackageInfo,
        options: &Options,
        app_info: Option<&Value>,
    ) -> Result<PlanView, String> {
        let plan = glue::build_plan(package, options, app_info, &self.inputs, self.quiet)?;
        Ok(glue::plan_view(&plan))
    }

    fn ensure_entitlement(
        &mut self,
        package: &PackageInfo,
        options: &Options,
    ) -> Result<String, String> {
        Ok(glue::ensure_entitlement(package, options))
    }

    fn resolve_keys(
        &mut self,
        package: &PackageInfo,
        plan: &PlanView,
        options: &Options,
    ) -> Result<KeyView, String> {
        let wanted: Vec<i64> = plan.depots.iter().map(|d| d.depot_id).collect();
        let keys = glue::resolve_raw_for_host(package, options, self.parsed.as_ref(), wanted);
        Ok(glue::key_view(&keys, options))
    }

    fn attach_flag_key(&mut self, keys: &mut KeyView, options: &Options, plan: &PlanView) {
        let mut result = glue::KeyResult {
            keys: keys.keys.clone(),
            origins: keys.origins.clone(),
            states: keys
                .keys
                .keys()
                .map(|depot| (*depot, "ok".to_string()))
                .collect(),
            config_vdf_error: String::new(),
            missing: Vec::new(),
        };
        glue::attach_flag_key(&mut result, &options.depotkey, &plan.fetchable, self.quiet);
        keys.keys = result.keys;
        keys.origins = result.origins;
    }

    /// Port of `_attempt_depot` (`fetch.py:1399`) and `_run_depot` retries sit
    /// in `fetch-rs`; this does one depot through DepotDownloaderMod, then
    /// counts what landed against the manifest.
    fn run_depot(&mut self, req: &DepotRequest) -> DepotReport {
        let started = Instant::now();
        let opts = &req.options;
        let mut report = DepotReport {
            depot: req.depot_id,
            manifest: req.manifest_id,
            role: req.role.clone(),
            ..DepotReport::default()
        };

        let exe = if opts.depotdownloader.trim().is_empty() {
            None
        } else {
            match depotdownloader_rs::port::locate_any(&opts.depotdownloader) {
                Ok(parts) => Some(parts),
                Err(message) => {
                    report.why = message;
                    report.fatal = true;
                    report.seconds = started.elapsed().as_secs_f64();
                    return report;
                }
            }
        };

        let force_validate = self.stuck.contains(&req.depot_id);
        let log_to = req
            .out_root
            .join(".zaku")
            .join("logs")
            .join(format!("dd-{}.log", req.depot_id));
        let mut extra = opts.extra.clone();
        if !opts.username.is_empty() {
            extra.push("-username".to_string());
            extra.push(opts.username.clone());
            extra.push("-password".to_string());
            extra.push(opts.password.clone());
        }
        let dl_opts = depotdownloader_rs::port::DownloadOptions {
            branch: String::new(),
            exe,
            max_threads: opts.thread_limit(),
            validate: opts.validate || force_validate,
            filelist: String::new(),
            language: String::new(),
            log_to: log_to.to_string_lossy().into_owned(),
            estimate: 0,
            manifest_files: None,
            keys_file: req.keys_file.clone(),
            app_token: req.token.clone(),
            extra,
        };

        let result = depotdownloader_rs::port::download_depot(
            req.appid,
            depot_value(req.depot_id, req.manifest_id, &req.role),
            req.target.clone(),
            dl_opts,
            Some(req.manifest_file.clone()),
            None,
            None,
        );

        let result = match result {
            Ok(result) => result,
            Err(message) => {
                if message.starts_with("DepotDownloaderMissing")
                    || message.contains("DepotDownloader not found")
                {
                    report.why = message;
                    report.fatal = true;
                } else {
                    report.why = message;
                    report.raised = true;
                }
                report.seconds = started.elapsed().as_secs_f64();
                return report;
            }
        };

        report.ok = result.ok;
        report.cancelled = result.cancelled;
        report.stuck = result.stuck;
        report.code = result.code;
        report.refused = result.refused.clone();
        report.seconds = (result.seconds * 10.0).round() / 10.0;
        report.transferred = result.transferred;
        report.built = built_date(&result.all_lines, req.manifest_id);

        if result.ok {
            match cdn_rs::port::tally(
                req.depot_id,
                req.manifest_id,
                req.key_hex.clone(),
                value_text(&req.target),
                value_text(&req.out_root),
                true,
            ) {
                Ok(counted) => {
                    let files = int_of(&counted["files"]);
                    let verified = int_of(&counted["verified"]);
                    let missing = counted["missing"].as_array().map_or(0, Vec::len);
                    let wrong = counted["wrong"].as_array().map_or(0, Vec::len);
                    report.files = if verified > 0 { verified } else { files };
                    report.bytes = int_of(&counted["bytes"]);
                    if missing > 0 || wrong > 0 {
                        report.ok = false;
                        report.fatal = true;
                        report.why = format!(
                            "{missing} file(s) absent and {wrong} present but not matching the manifest, after the downloader reported success"
                        );
                    }
                }
                Err(error) => {
                    report.ok = false;
                    report.fatal = true;
                    report.why = error;
                }
            }
        } else if result.stuck {
            report.why = format!(
                "produced nothing for {STUCK_TIMEOUT}s (no output and no new bytes), so it was stopped"
            );
        } else if !result.refused.is_empty() {
            report.why = result.refused.clone();
        } else {
            report.why = tail_reason(&result.tail);
        }

        if report.stuck {
            self.stuck.insert(req.depot_id);
        } else {
            self.stuck.remove(&req.depot_id);
        }
        report
    }

    fn tally(
        &mut self,
        depot_id: i64,
        manifest_id: i64,
        key_hex: &str,
        target: &Path,
        out: &Path,
    ) -> Census {
        match cdn_rs::port::tally(
            depot_id,
            manifest_id,
            key_hex.to_string(),
            value_text(target),
            value_text(out),
            true,
        ) {
            Ok(counted) => Census {
                expected: int_of(&counted["expected"]),
                files: int_of(&counted["files"]),
                bytes: int_of(&counted["bytes"]),
                missing: counted["missing"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .map(|item| item.as_str().unwrap_or("").to_string())
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            Err(_) => Census::default(),
        }
    }

    fn checkpoint_completed(
        &mut self,
        out: &Path,
        appid: i64,
        depot_id: i64,
        manifest_id: i64,
    ) -> Option<String> {
        checkpoint_rs::port::completed(value_text(out), appid, depot_id, manifest_id)
            .ok()
            .flatten()
            .map(|entry| {
                entry
                    .get("built")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            })
    }

    fn checkpoint_mark(
        &mut self,
        out: &Path,
        appid: i64,
        depot_id: i64,
        manifest_id: i64,
        dest: &Path,
        files: i64,
        bytes: i64,
        built: &str,
    ) {
        let _ = checkpoint_rs::port::mark(
            value_text(out),
            appid,
            depot_id,
            manifest_id,
            value_text(dest),
            files,
            bytes,
            built.to_string(),
        );
    }

    fn write_record(
        &mut self,
        appid: i64,
        outcome: &Outcome,
        plan: &PlanView,
        keys: &KeyView,
        options: &Options,
        fetched: &BTreeMap<i64, DepotReport>,
    ) {
        glue::write_record(appid, outcome, plan, keys, options, fetched, self.quiet);
    }

    fn write_library_entry(
        &mut self,
        plan: &PlanView,
        target: &Path,
        options: &Options,
    ) -> Result<String, String> {
        glue::write_library_entry(plan, target, options)
    }

    fn probe_depotdownloader(&mut self) -> Vec<String> {
        Vec::new()
    }
}
