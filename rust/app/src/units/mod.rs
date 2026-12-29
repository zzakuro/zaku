//! Written by `rust-anything app lift`: every command is answered in Rust.

use std::process::ExitCode;

use clap::ArgMatches;

mod appinfo;
mod archive;
mod auth;
mod autopatch;
mod batch;
pub use common::{
    argument_error, banner, err_line, expand_user, home_dir, join_path, norm_path, out_line,
    out_text,
};
pub use config::config_file;
pub mod common;
mod config;
mod crackzip;
mod csrin;
mod depotdownloader;
mod dlm;
mod entitlement;
mod fetch;
mod fix;
mod fixapply;
mod fixauth;
mod fixrecord;
mod library;
mod luatools;
mod onlinefix;
mod plan;
mod prep;
mod probe;
mod provider;
mod steamapi;
mod steamcmd;
mod upload;
mod verify_depot;

/// Wire the Steam store transport once, before any command runs.
pub fn install_transport() {
    steamapi::install_transport();
}

pub fn dispatch(command: &str, matches: &ArgMatches) -> Option<ExitCode> {
    match command {
        "describe" | "luatools" => Some(luatools::run(command, matches)),
        "upload" => Some(upload::run(command, matches)),
        "fixes" => Some(fixrecord::run(command, matches)),
        "scan" => Some(prep::run(command, matches)),
        "csrin" => Some(csrin::run(command, matches)),
        "onlinefix" => Some(onlinefix::run(command, matches)),
        "download" => Some(dlm::run(command, matches)),
        "depots" | "tools" => Some(depotdownloader::run(command, matches)),
        "provider" => Some(provider::run(command, matches)),
        "fix" => Some(fix::run(command, matches)),
        "crack" => Some(crackzip::run(command, matches)),
        "autopatch" => Some(autopatch::run(command, matches)),
        "info" => Some(appinfo::run(command, matches)),
        "search" => Some(steamapi::run(command, matches)),
        "plan" => Some(plan::run(command, matches)),
        "get" | "getraw" | "auto" => Some(fetch::run(command, matches)),
        "verify" => Some(verify_depot::run(command, matches)),
        "probe" | "harvest" | "owned" => Some(probe::run(command, matches)),
        "batch" => Some(batch::run(command, matches)),
        "app" | "licenses" => Some(steamcmd::run(command, matches)),
        "library" => Some(library::run(command, matches)),
        "auth" => Some(fixauth::run(command, matches)),
        "archive" => Some(archive::run(command, matches)),
        "entitlement" => Some(entitlement::run(command, matches)),
        "fixapply" => Some(fixapply::run(command, matches)),
        "config" => Some(config::run(command, matches)),
        _ => None,
    }
}
