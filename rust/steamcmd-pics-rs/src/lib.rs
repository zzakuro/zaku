//! Python bindings for `steamcmd_pics.py`, plus the native Rust fetch helpers in `port.rs`.
//! The bindings are feature-gated so `rust/app` can link the crate as a plain library.

#![allow(clippy::too_many_arguments)]
#![cfg_attr(not(feature = "python-module"), allow(dead_code, unused_imports))]

pub mod port;

/// rusty_alloc: faster than the system allocator per call, and batches on all cores do
/// not serialize on it.
#[cfg(feature = "global-allocator")]
#[global_allocator]
static GLOBAL: rusty_alloc_api::RustyAlloc = rusty_alloc_api::RustyAlloc;

#[cfg(feature = "python-module")]
include!("bindings.rs");
