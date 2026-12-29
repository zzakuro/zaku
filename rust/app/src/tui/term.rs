//! The terminal layer for `zaku tui`: keys, size, the alternate screen.
//!
//! Windows needs no crate: the console mode is set through `kernel32` and keys
//! come from `msvcrt`'s `_kbhit`/`_getwch` on a real console. A stream that is
//! not a console (a pipe, or a pty) is read on a thread. Every other platform
//! reads keys on a thread too, after `stty` puts the tty in raw mode.

use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub const MIN_W: usize = 34;
pub const MIN_H: usize = 8;

pub const RESET: &str = "\x1b[0m";

/// One chunk of input as a key name. Pure, so the mapping is checkable.
pub fn key_from(chunk: &str) -> String {
    let named = match chunk {
        "\r" | "\n" => Some("enter"),
        "\x1b" => Some("esc"),
        " " => Some("space"),
        "\t" => Some("tab"),
        "\x7f" | "\x08" => Some("backspace"),
        "\x03" => Some("ctrl-c"),
        _ => None,
    };
    if let Some(name) = named {
        return name.to_string();
    }
    let chars: Vec<char> = chunk.chars().collect();
    let arrow = |c: char| match c {
        'H' => Some("up"),
        'P' => Some("down"),
        'K' => Some("left"),
        'M' => Some("right"),
        _ => None,
    };
    if chars.len() == 2 && (chars[0] == '\x00' || chars[0] == '\u{e0}') {
        return arrow(chars[1]).unwrap_or("").to_string();
    }
    if chars.len() >= 3 && chars[0] == '\x1b' && chars[1] == '[' {
        return match chars[2] {
            'A' => "up",
            'B' => "down",
            'C' => "right",
            'D' => "left",
            _ => "",
        }
        .to_string();
    }
    if chars.len() == 1 && chars[0] != '\x00' && chars[0] != '\u{e0}' {
        return chars[0].to_string();
    }
    String::new()
}

#[cfg(windows)]
mod win {
    pub const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    pub const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    pub const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Coord {
        pub x: i16,
        pub y: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct SmallRect {
        pub left: i16,
        pub top: i16,
        pub right: i16,
        pub bottom: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct ScreenBufferInfo {
        pub size: Coord,
        pub cursor: Coord,
        pub attributes: u16,
        pub window: SmallRect,
        pub maximum_window_size: Coord,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetStdHandle(which: u32) -> isize;
        pub fn GetConsoleMode(handle: isize, mode: *mut u32) -> i32;
        pub fn SetConsoleMode(handle: isize, mode: u32) -> i32;
        pub fn GetConsoleScreenBufferInfo(handle: isize, info: *mut ScreenBufferInfo) -> i32;
    }

    #[link(name = "msvcrt")]
    unsafe extern "C" {
        pub fn _kbhit() -> i32;
        pub fn _getwch() -> u16;
    }
}

/// Keys off a stream that is not a Windows console, read on a thread.
struct StreamKeys {
    rx: Receiver<Option<char>>,
    eof: bool,
}

impl StreamKeys {
    fn new() -> Self {
        let (tx, rx): (Sender<Option<char>>, Receiver<Option<char>>) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin();
            let mut buf = [0u8; 1];
            let mut pending: Vec<u8> = Vec::new();
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        pending.push(buf[0]);
                        if let Ok(text) = std::str::from_utf8(&pending) {
                            for ch in text.chars() {
                                if tx.send(Some(ch)).is_err() {
                                    return;
                                }
                            }
                            pending.clear();
                        } else if pending.len() >= 4 {
                            let text = String::from_utf8_lossy(&pending).into_owned();
                            for ch in text.chars() {
                                if tx.send(Some(ch)).is_err() {
                                    return;
                                }
                            }
                            pending.clear();
                        }
                    }
                }
            }
            let _ = tx.send(None);
        });
        Self { rx, eof: false }
    }

    fn take(&mut self, timeout: f64) -> String {
        if self.eof {
            return String::new();
        }
        let wait = Duration::from_secs_f64(timeout.max(0.0));
        let char = match self.rx.recv_timeout(wait) {
            Ok(Some(ch)) => ch,
            Ok(None) | Err(RecvTimeoutError::Disconnected) => {
                self.eof = true;
                return String::new();
            }
            Err(RecvTimeoutError::Timeout) => return String::new(),
        };
        if char != '\x1b' {
            let mut out = String::new();
            out.push(char);
            return out;
        }
        let mut rest = String::new();
        while rest.chars().count() < 2 {
            match self.rx.recv_timeout(Duration::from_millis(5)) {
                Ok(Some(more)) => rest.push(more),
                Ok(None) | Err(RecvTimeoutError::Disconnected) => {
                    self.eof = true;
                    break;
                }
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
        let mut out = String::from("\x1b");
        out.push_str(&rest);
        out
    }
}

/// The only type here that knows a screen exists.
pub struct Terminal {
    pub colour: bool,
    stream: Option<StreamKeys>,
    #[cfg(not(windows))]
    saved: Option<String>,
    active: bool,
}

impl Terminal {
    pub fn new(colour: bool) -> Self {
        Self {
            colour,
            stream: None,
            #[cfg(not(windows))]
            saved: None,
            active: false,
        }
    }

    /// VT on Windows; cbreak elsewhere.
    pub fn enable(&mut self) {
        #[cfg(windows)]
        {
            let kernel = win::STD_OUTPUT_HANDLE;
            unsafe {
                let handle = win::GetStdHandle(kernel);
                let mut mode: u32 = 0;
                if win::GetConsoleMode(handle, &mut mode) != 0
                    && win::SetConsoleMode(handle, mode | win::ENABLE_VIRTUAL_TERMINAL_PROCESSING)
                        == 0
                {
                    self.colour = false;
                }
                let input = win::GetStdHandle(win::STD_INPUT_HANDLE);
                let mut input_mode: u32 = 0;
                if win::GetConsoleMode(input, &mut input_mode) == 0 {
                    // No console but a tty is a pty, and a pty speaks ANSI.
                    self.stream = Some(StreamKeys::new());
                }
            }
        }
        #[cfg(not(windows))]
        {
            let is_tty = std::io::IsTerminal::is_terminal(&std::io::stdin());
            if is_tty {
                let saved = std::process::Command::new("stty")
                    .arg("-g")
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
                let set = std::process::Command::new("stty")
                    .args(["raw", "-echo"])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if set {
                    self.saved = saved;
                } else {
                    self.stream = Some(StreamKeys::new());
                }
            } else {
                self.stream = Some(StreamKeys::new());
            }
        }
    }

    fn restore(&mut self) {
        if self.active && self.colour {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(format!("{RESET}\x1b[?25h\x1b[?1049l").as_bytes());
            let _ = out.flush();
        }
        self.active = false;
        #[cfg(not(windows))]
        {
            if let Some(saved) = self.saved.take() {
                let _ = std::process::Command::new("stty").arg(saved).status();
            }
        }
    }

    pub fn enter(&mut self) {
        self.enable();
        self.active = true;
        if self.colour {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J");
            let _ = out.flush();
        }
    }

    pub fn size(&self) -> (usize, usize) {
        #[cfg(windows)]
        {
            unsafe {
                let handle = win::GetStdHandle(win::STD_OUTPUT_HANDLE);
                let mut info = win::ScreenBufferInfo::default();
                if win::GetConsoleScreenBufferInfo(handle, &mut info) != 0 {
                    let columns = (info.window.right - info.window.left + 1).max(1) as usize;
                    let lines = (info.window.bottom - info.window.top + 1).max(1) as usize;
                    return (columns.max(MIN_W), lines.max(MIN_H));
                }
            }
            (100, 30)
        }
        #[cfg(not(windows))]
        {
            if let Ok(output) = std::process::Command::new("stty").arg("size").output()
                && output.status.success()
            {
                let text = String::from_utf8_lossy(&output.stdout);
                let mut parts = text.split_whitespace();
                if let (Some(lines), Some(columns)) = (parts.next(), parts.next())
                    && let (Ok(lines), Ok(columns)) =
                        (lines.parse::<usize>(), columns.parse::<usize>())
                {
                    return (columns.max(MIN_W), lines.max(MIN_H));
                }
            }
            (100, 30)
        }
    }

    pub fn write(&self, lines: &[String]) {
        let body = lines.join("\r\n");
        let mut out = std::io::stdout().lock();
        if self.colour {
            let _ = out.write_all(b"\x1b[H\x1b[2J");
            let _ = out.write_all(body.as_bytes());
        } else {
            let _ = out.write_all(body.as_bytes());
            let _ = out.write_all(b"\r\n");
        }
        let _ = out.flush();
    }

    /// One key, or `""` when nothing was pressed inside `timeout`.
    pub fn read_key(&mut self, timeout: f64) -> String {
        if let Some(stream) = self.stream.as_mut() {
            return key_from(&stream.take(timeout));
        }
        let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
        loop {
            let chunk = self.poll();
            if !chunk.is_empty() {
                return key_from(&chunk);
            }
            if Instant::now() >= deadline {
                return String::new();
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    fn poll(&self) -> String {
        #[cfg(windows)]
        {
            unsafe {
                if win::_kbhit() == 0 {
                    return String::new();
                }
                let first = win::_getwch();
                if first == 0x00 || first == 0xe0 {
                    let mut out = String::new();
                    out.push(first as u8 as char);
                    if win::_kbhit() != 0 {
                        let second = win::_getwch();
                        out.push(char::from_u32(second as u32).unwrap_or('\u{fffd}'));
                    }
                    return out;
                }
                let mut out = String::new();
                out.push(char::from_u32(first as u32).unwrap_or('\u{fffd}'));
                out
            }
        }
        #[cfg(not(windows))]
        {
            String::new()
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.restore();
    }
}
