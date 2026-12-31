// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! Lumen: a light Windows browser that puts idle tabs to sleep.
//!
//! `core` holds pure logic, `win` talks to Win32 and WebView2, `ipc` defines the messages
//! exchanged with the interface, and `app` ties them together.
pub mod app;
pub mod core;
pub mod ipc;
pub mod win;
