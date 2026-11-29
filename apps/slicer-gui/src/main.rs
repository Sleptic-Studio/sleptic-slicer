// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Sleptic Slicer's desktop app. Everything lives in the library; this
//! binary only starts it.

// A release build on Windows is a GUI program, so starting it from Explorer
// opens no console window beside it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// mimalloc for every Rust allocation. With Windows' default heap, freeing a
// large slice (millions of contour rings) took 27 s and slowed everything
// beside it (an Auto prepare: 28 s instead of 2.5), so the app grew slower
// over a session until restarted. The manifest's segment heap (build.rs)
// fixed that; mimalloc is a further 2-6% faster on slicing and Auto prepare.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    sc_slicer_gui::run()
}
