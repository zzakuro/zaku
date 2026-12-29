//! The Tauri desktop shell for zaku.
//!
//! With arguments, the binary is the zaku command line, so jobs and
//! sub-commands that re-run `current_exe()` keep working. With no arguments,
//! it starts the same loopback server as `zaku web` and opens it in a window.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::net::TcpListener;
use std::process::ExitCode;

use tauri::{WebviewUrl, WebviewWindowBuilder};

fn main() -> ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.len() > 1 {
        return zaku::run();
    }

    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("zaku: could not start the server: {err}");
            return ExitCode::FAILURE;
        }
    };
    let port = match listener.local_addr() {
        Ok(addr) => addr.port(),
        Err(err) => {
            eprintln!("zaku: could not start the server: {err}");
            return ExitCode::FAILURE;
        }
    };
    std::thread::spawn(move || {
        if let Err(err) = zaku::web::serve_listener(listener, String::new(), None, 0) {
            eprintln!("zaku: the web server stopped: {err}");
        }
    });

    let url = format!("http://127.0.0.1:{port}/");
    let parsed = match url.parse::<tauri::Url>() {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("zaku: bad address {url}: {err}");
            return ExitCode::FAILURE;
        }
    };
    let result = tauri::Builder::default()
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(parsed.clone()))
                .title("zaku")
                .inner_size(1280.0, 860.0)
                .min_inner_size(760.0, 560.0)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!());
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("zaku: window failed: {err}");
            ExitCode::FAILURE
        }
    }
}
