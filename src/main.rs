// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use lumen::app::{self, Options};
use lumen::win::system;

fn main() {
    let options = Options::parse(std::env::args().skip(1));
    if let Err(error) = app::run(options) {
        system::error_box(&format!("Lumen could not start.\n\n{error}"));
        std::process::exit(1);
    }
}
