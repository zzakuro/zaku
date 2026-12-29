//! The Rust web front end for `zaku web`, replacing `zaku_webapp.py`.
//!
//! Axum on loopback, the static page embedded with `include_bytes!`, and the
//! same token, JSON shapes and headers the recorded HTTP cases expect.

pub mod data;
pub mod http;
pub mod jobs;
pub mod state;

use std::ffi::OsString;
use std::process::ExitCode;
use std::sync::Arc;

use axum::Router;

use data::DEFAULT_PORT;
use state::{Server, env_trimmed};

struct Options {
    host: String,
    port: u16,
    token: String,
    out: Option<String>,
    max_running: u32,
}

fn parse_args(args: &[OsString]) -> Result<Result<Options, ()>, String> {
    let mut host = "127.0.0.1".to_string();
    let mut port = DEFAULT_PORT;
    let mut token = env_trimmed("ZAKU_TOKEN");
    let mut out: Option<String> = None;
    let mut max_running = 0u32;
    let mut i = 0usize;
    while i < args.len() {
        let raw = args[i].to_string_lossy().into_owned();
        if raw == "--help" || raw == "-h" {
            return Ok(Err(()));
        }
        let (name, inline) = match raw.split_once('=') {
            Some((n, v)) => (n.to_string(), Some(v.to_string())),
            None => (raw.clone(), None),
        };
        let take_value = |i: &mut usize| -> Result<String, String> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            *i += 1;
            if *i >= args.len() {
                return Err(format!("argument {name}: expected one argument"));
            }
            Ok(args[*i].to_string_lossy().into_owned())
        };
        match name.as_str() {
            "--host" => host = take_value(&mut i)?,
            "--port" => {
                let v = take_value(&mut i)?;
                port = v
                    .parse::<u16>()
                    .map_err(|_| format!("argument --port: invalid int value: '{v}'"))?;
            }
            "--token" => token = take_value(&mut i)?,
            "--out" => out = Some(take_value(&mut i)?),
            "--max-running" => {
                let v = take_value(&mut i)?;
                max_running = v
                    .parse::<u32>()
                    .map_err(|_| format!("argument --max-running: invalid int value: '{v}'"))?;
            }
            "--json" | "--quiet" => {}
            other => return Err(format!("unrecognized arguments: {other}")),
        }
        i += 1;
    }
    Ok(Ok(Options {
        host,
        port,
        token,
        out,
        max_running,
    }))
}

/// Entry point for `zaku web ...`; argv holds everything after `web`.
pub fn main(args: &[OsString]) -> ExitCode {
    let options = match parse_args(args) {
        Ok(Ok(options)) => options,
        Ok(Err(())) => {
            let text = crate::help_text::subcommand("web").unwrap_or_default();
            crate::out_text(&text);
            return ExitCode::SUCCESS;
        }
        Err(msg) => {
            eprintln!("zaku: error: {msg}");
            return ExitCode::from(2);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("zaku: could not start the server: {err}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(serve(options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("zaku: could not start the server: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Serves the web UI on a listener the caller already bound, for the desktop app.
pub fn serve_listener(
    listener: std::net::TcpListener,
    token: String,
    out: Option<String>,
    max_running: u32,
) -> std::io::Result<()> {
    let max_running = if max_running == 0 {
        Server::default_max_running()
    } else {
        max_running
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        listener.set_nonblocking(true)?;
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let server = Arc::new(Server::new(token, out, max_running));
        let app = Router::new()
            .fallback(http::handle)
            .with_state(server);
        axum::serve(listener, app).await
    })
}

async fn serve(options: Options) -> std::io::Result<()> {
    let max_running = if options.max_running == 0 {
        Server::default_max_running()
    } else {
        options.max_running
    };
    let server = Arc::new(Server::new(
        options.token.clone(),
        options.out.clone(),
        max_running,
    ));
    let addr = format!("{}:{}", options.host, options.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    let port = listener
        .local_addr()
        .map(|a| a.port())
        .unwrap_or(options.port);
    let app = Router::new()
        .fallback(http::handle)
        .with_state(server.clone());
    println!("zaku on http://{}:{}/", options.host, port);
    println!("  depots land in {}", server.root);
    if options.token.is_empty() {
        println!("  no token set, so anything that can reach this address can patch games");
    }
    if !matches!(options.host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        println!(
            "  bound to {}, which is every interface -- set a token if this is not a machine only you can reach",
            options.host
        );
    }
    axum::serve(listener, app).await
}
