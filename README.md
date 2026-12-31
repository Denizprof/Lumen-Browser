<img src="assets/lumen.svg" width="72" alt="">

# Lumen

A small Windows browser written in Rust. It looks and works like the browser you already know, and puts idle tabs to sleep so they stop using your processor and memory.

![New tab page, light theme](docs/light.png)

<details><summary>Dark theme</summary>

![New tab page, dark theme](docs/dark.png)

</details>

## Features

- **Tabs that rest.** Background tabs go to sleep after a while, sooner when the PC is short of memory. A dashed ring marks a resting tab. Tabs that play sound, use the camera, download a file or that you marked "always keep awake" stay on, and a page with text you typed is never switched off.
- **Familiar window.** Tab strip with groups, pinning and drag to reorder, address bar with suggestions, bookmarks bar, find in page, zoom, full screen, printing and developer tools.
- **Private tabs** that keep no history, cookies or session.
- **History, bookmarks and downloads** with search, pause and resume, plus import from Chrome, Edge and Brave.
- **Control over sites.** Camera, microphone, location and other permissions are asked once per site and can be taken back. Pop-ups you did not ask for are blocked, and tracking protection has three levels.
- **Task manager** that shows the memory each page really uses.
- Light and dark theme, English and Turkish. Tabs come back after a restart or a crash.

Lumen has no account, sync or telemetry of its own. Everything is stored in `%LOCALAPPDATA%\Lumen`. Pages are shown by Microsoft's WebView2 engine, which follows its own privacy terms. Browser extensions are not supported.

## Run it

You need Windows 10 or 11 with the [WebView2 runtime](https://developer.microsoft.com/microsoft-edge/webview2/) (part of Windows 11) and [Rust](https://rustup.rs) with the MSVC toolchain.

```powershell
cargo run --release
```

The finished program is a single file, `target\release\lumen.exe`. Options: `lumen.exe [address] [--data-dir folder]`.

## Shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+T, Ctrl+W, Ctrl+Shift+T | New tab, close tab, reopen closed tab |
| Ctrl+Shift+N | New private tab |
| Ctrl+Tab, Ctrl+1 to 9 | Next tab, go to a tab |
| Ctrl+L, Ctrl+F, Ctrl+D | Address bar, find, bookmark |
| Ctrl+H, Ctrl+J, Ctrl+Shift+O | History, downloads, bookmarks |
| Ctrl+Shift+B, Ctrl+Shift+E | Bookmarks bar, task manager |
| Ctrl+Shift+S | Put all background tabs to sleep |

## How it is built

| Part | Role |
| --- | --- |
| `src/core` | Tabs, sleep rules, addresses, suggestions, storage. No Windows code, fully unit tested. |
| `src/win` | The window and WebView2, through the `windows` and `webview2-com` crates. No UI framework. |
| `src/app` | Connects the two. Callbacks only queue events, which are then handled one at a time. |
| `ui` | The interface in plain HTML, CSS and JavaScript, compiled into the program. |

The interface and the web page are two layers of one window. When a menu opens, Lumen cuts its shape out of the page layer, so the page never moves or redraws. Web pages have no channel to the browser.

## Tests

```powershell
cargo test --lib
cargo build; node e2e/run.mjs   # needs Node 22 or newer
```

The end-to-end tests start real windows with temporary profiles and leave your own data alone.

## License

Copyright (C) 2026 Denizprof. Lumen is open source under the [GNU GPL v3](LICENSE) with the attribution terms in [NOTICE](NOTICE). You may use, change and share it, also commercially, if you share the source of your version, keep the credit, say that it is based on Lumen, and give it your own name and logo.

Lumen is not affiliated with Google or Microsoft.
