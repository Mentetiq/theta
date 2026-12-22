<div align="center">
  <img src="docs/banner.png?v=6" alt="Theta — AI coding agent for Windows, Linux and macOS by Mentetiq" width="100%" />
</div>

<p align="center">
  <a href="https://github.com/Mentetiq/theta/releases/latest"><img src="docs/badges/download.svg?v=3" alt="Download Theta for Windows, Linux and macOS" /></a>
</p>

## 01 / About

**Theta** is a native cross-platform AI coding agent written in Rust (Tauri 2) for **Windows, Linux and macOS**, shipped as a single portable binary that uses the system webview (WebView2 on Windows, WebKitGTK on Linux, WKWebView on macOS).
It reads and edits your project, runs shell commands with approvals, connects to models and tools, and keeps everything you need on the right side of the window — files, changes, editor, interactive terminal and browser.

Part of the **Mentetiq** ecosystem: small, sharp software that does one job well.

**Brand assets:** [`logo.svg`](logo.svg) · [`logo.png`](logo.png) · [`logo-mark.svg`](logo-mark.svg) (dark) · [`logo-mark-white.svg`](logo-mark-white.svg) (light) · [`docs/banner.svg`](docs/banner.svg)

## 02 / Install

> **TL;DR** — download the build for your OS, run it, done. No installer, no Node.js, no Electron, no runtime folders.

### Option A — download the ready build

Open **[Releases → latest](https://github.com/Mentetiq/theta/releases/latest)** and grab the file for your platform:

| Platform | File | Run |
| :--- | :--- | :--- |
| Windows (x64) | `Theta.exe` (also in the repo root) | double-click, or `Theta.exe` |
| Linux (x64) | `Theta-linux-x86_64` | `chmod +x Theta-linux-x86_64 && ./Theta-linux-x86_64` |
| macOS (Apple Silicon) | `Theta-macos-arm64` | `chmod +x Theta-macos-arm64 && xattr -d com.apple.quarantine Theta-macos-arm64 && ./Theta-macos-arm64` |

The app is portable: settings live in the per-user Theta data folder (`%APPDATA%\Theta` on Windows, `~/.config/Theta` on Linux, `~/Library/Application Support/Theta` on macOS). For an OS reinstall, open **Settings → Data → Make portable**: Theta copies settings, chats, skills and keys next to `Theta.exe` into `Theta-data/` and uses that folder on every next launch.

- **Windows:** if SmartScreen appears, choose **More info → Run anyway** (the build is not code-signed).
- **macOS:** the build is not notarized; right-click → **Open** or clear the quarantine flag as shown above.
- On first launch Theta checks for a running **OpenCode** service and connects automatically. No OpenCode? Open **Settings → Providers**, pick a preset (OpenAI, Anthropic, Gemini, OpenRouter, DeepSeek, Groq, Mistral, xAI, Ollama…) and paste an API key — or use a local Ollama model for free.

**Requirements**

| | |
| :--- | :--- |
| OS | Windows 10 / 11 (x64), Linux (x64), macOS 11+ (Apple Silicon) |
| Runtime | System webview: WebView2 (Windows), WebKitGTK 4.1 (Linux), WKWebView (macOS) |
| Internet | Needed for cloud models; local Ollama and local bridges work offline |
| Disk | One portable binary, ~7–10 MB |

### Option B — build from source

You need Rust stable. Node.js is **not** needed to build the app.

**Windows** (MSVC toolchain, WebView2 runtime):

```powershell
git clone https://github.com/Mentetiq/theta.git
cd theta
cargo build --release
# result: target\release\theta.exe
```

**Linux** (Ubuntu 22.04 / Debian 12 package names; WebKitGTK 4.1 is required):

```bash
sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev patchelf build-essential curl wget file
git clone https://github.com/Mentetiq/theta.git
cd theta
cargo build --release
# result: target/release/theta
```

**macOS** (Xcode command line tools):

```bash
xcode-select --install
git clone https://github.com/Mentetiq/theta.git
cd theta
cargo build --release
# result: target/release/theta
```

Optional checks (all platforms):

```bash
cargo test
cargo clippy --all-targets --all-features -- -D warnings
# Windows-only UI end-to-end test (Playwright + WebView2 CDP):
cd tests; npm install; npm test
```

## 03 / Quick start

1. **Open a project** — choose a folder in the title bar.
2. **Pick a model** — OpenCode bridge, a provider preset, Ollama or your own CLI bridge.
3. **Describe the task** — Theta reads files, edits them, runs commands with approval and verifies the result.

Right-side workspace and shortcuts:

| Panel | Shortcut | What it does |
| :--- | :--- | :--- |
| Files / Changes / Editor | `Ctrl + Shift + B` | Project tree, unified diffs with revert, CodeMirror editor |
| Interactive terminal | `Ctrl + Backquote` | Real PTY shell in xterm.js — PowerShell (ConPTY) on Windows, bash/zsh on Linux and macOS; multi-tab, persistent `cd` |
| Built-in browser | `Ctrl + Shift + E` | Address bar, back/forward/reload, localhost previews, agent browser tools |
| Settings | `Ctrl + ,` | Interface, languages, themes, chat, skills, servers, providers, bridges |
| Sidebar | `Ctrl + B` | Conversation history and search |

## 04 / Highlights

<table>
<tr>
<td width="50%" valign="top">

**Models & providers**

- OpenCode bridge in one click — no API key, no Base URL
- OpenAI-compatible APIs with Chat Completions → Responses fallback
- Anthropic Messages, Google Gemini, Ollama
- Custom CLI bridges: any command, prompt on `stdin`, answer on `stdout`
- `opencode.json` import, model discovery, brand icons

</td>
<td width="50%" valign="top">

**Agent tools**

- `read_file`, `list_files`, `grep`, `write_file`, `edit_file`
- `run_command` — PowerShell on Windows, bash/sh on Linux and macOS; timeout, process-tree stop, approvals
- `fetch_url` — bounded HTTP reader with HTML cleanup
- `load_skill` — reads `SKILL.md` instructions and bundled resources
- MCP tools (stdio + Streamable HTTP)
- `browser_open`, `browser_read`, `browser_click`, `browser_type`, `browser_screenshot`

</td>
</tr>
<tr>
<td valign="top">

**Real Agent Skills**

- Folders with `SKILL.md` (YAML `name`/`description` + Markdown) and `references/`, `scripts/`, `assets/`
- Discovered in the project, home folders, Theta's folder and custom folders
- Bundled `rust-qua` preinstalled on first run
- Search, `@name` mentions, archive on delete (in Theta's data folder), one-click reinstall

</td>
<td valign="top">

**Interface & safety**

- 13 languages, **English by default**; switch in Settings → Interface → Language
- 16 colour themes, light/dark/system, accent colours, density and font settings
- API keys encrypted at rest: DPAPI on Windows, ChaCha20-Poly1305 with a per-user key on Linux and macOS
- File tools confined to the workspace; approvals for commands, edits and MCP
- Projects: custom name, uploaded icon and color per folder (workspace menu → Project settings)
- Queue messages, edit messages, export/import chats as JSON, token telemetry

</td>
</tr>
</table>

## 05 / Screenshots

| Interface | Skills & archive |
| :---: | :---: |
| ![Interface](docs/screenshots/interface.png) | ![Skills](docs/screenshots/skills.png) |

## 06 / Stack

<p align="center">
  <code>RUST</code> &nbsp;·&nbsp; <code>TAURI 2</code> &nbsp;·&nbsp; <code>WEBVIEW2 / WEBKITGTK / WKWEBVIEW</code> &nbsp;·&nbsp; <code>XTERM.JS</code> &nbsp;·&nbsp; <code>PTY</code> &nbsp;·&nbsp; <code>MCP</code>
</p>

## 07 / Structure

```text
Theta-Rust/
  Cargo.toml, Cargo.lock, build.rs, tauri.conf.json
  capabilities/default.json   Tauri permissions for the main window
  assets/skills/rust-qua/     bundled rust-qua skill (seeded on first run)
  src/
    main.rs                   Tauri entry, window, events, cleanup
    api.rs                    window.theta.* IPC dispatcher
    store.rs                  settings, sessions, providers, skills, bridges, secret encryption
    agent.rs                  agent loop, approvals, queue, message editing
    llm.rs                    OpenAI/Anthropic/Gemini streaming, bridges, tool-call parser
    tools.rs                  file tools, grep, fetch_url, shell execution, path safety
    mcp.rs                    MCP stdio + Streamable HTTP client and tool cache
    skills.rs                 SKILL.md discovery/parsing, archive and install
    browser.rs                built-in browser window and agent browser tools
    pty_terminal.rs           PTY interactive terminals (ConPTY on Windows, POSIX PTY elsewhere)
    custom_bridge.rs          custom CLI bridges (stdin/stdout)
    opencode_bridge.rs        OpenCode service discovery and bridge
    provider_config.rs        opencode.json import, Ollama, model lists
    chat_transfer.rs          chat export/import JSON
    terminal.rs, netcheck.rs, util.rs
  ui/                         built React UI + theta-shim.js
    theta-enhance.js          localization, skills search/archive
    i18n-data.js              translations for 13 languages (English default)
    theta-panels.js           right-side terminal and browser panels
    vendor/                   xterm.js + fit addon (MIT)
  .github/workflows/build.yml CI: fmt, clippy, tests and release builds on Windows, Linux, macOS
  tests/                      e2e (Playwright + WebView2 CDP) and mock servers
  docs/                       banner, badges and screenshots
  logo.svg, logo.png          Theta logo (circle with centered crossbar)
  logo-mark*.svg              transparent monochrome mark for dark/light surfaces
  Theta.exe                   ready-to-run Windows release binary
```

## 08 / Configuration

Theta stores everything in one per-user data folder:

| Platform | Data folder |
| :--- | :--- |
| Windows | `%APPDATA%\Theta` |
| Linux | `~/.config/Theta` (or `$XDG_CONFIG_HOME/Theta`) |
| macOS | `~/Library/Application Support/Theta` |

| Path (inside the data folder) | Contents |
| :--- | :--- |
| `settings.json` | settings, providers, active model, language, theme, projects (name/icon/color), bridges, MCP servers |
| `sessions/*.json` | chat history and file-change diffs |
| `skills/` | Theta's own skills (including bundled `rust-qua`) |
| `skills-archive/` | deleted skills kept for one-click reinstall |
| `shell-helper.ps1` | Windows only: PowerShell helper with UTF-8 defaults |
| `screenshots/` | browser screenshots saved by the agent |
| `secret.key` | Linux/macOS only: per-user key for encrypting saved secrets (0600) |

API keys and the OpenCode bridge password are encrypted at rest (DPAPI on Windows, ChaCha20-Poly1305 on Linux and macOS) and never returned to the UI. You can override the data folder with the `THETA_USER_DATA` environment variable. To survive an OS reinstall, enable **Settings → Data → Make portable**: data is copied to `Theta-data/` next to the executable and used automatically from then on.

## 09 / Verified

- `cargo fmt --check` — clean.
- `cargo clippy --all-targets --all-features -- -D warnings` — clean on Windows.
- `cargo test` — 25 unit tests (SKILL.md parser, path safety, HTML extraction, tool-call/bridge parsing, MCP SSE/names/schemas, secret encryption round-trip, secret redaction, URL-origin checks, link-local/metadata blocking, export file names).
- GitHub Actions **build** workflow — fmt, clippy, tests and release build on `windows-latest`, `ubuntu-22.04` and `macos-latest` (`.github/workflows/build.yml`).
- `tests/e2e.mjs` on the release binary via WebView2 CDP: provider setup, streaming chat, full tool loop with approvals and reverts, skills (`rust-qua` seeded, search, archive, one-click install, `@` mention, `load_skill` with resource file), languages (`en`/`de`/`ru`/`zh` and persistence), MCP probe/save/call, custom CLI bridge, chat export/import, files/terminal/network, OpenCode bridge, Responses fallback, HTTP 401 card, reasoning, abort, window controls.
- Interactive terminal checked separately: xterm.js panel renders a real PowerShell prompt, `Write-Output` appears in the terminal, second tab opens, 0 page errors.

## 10 / Limitations

- Linux needs WebKitGTK 4.1 at runtime (preinstalled on Ubuntu 22.04+ desktops; on minimal systems install `libwebkit2gtk-4.1-0`). macOS builds target Apple Silicon (`macos-latest`); Intel Macs can build from source.
- `browser_screenshot` captures the screen region of the browser panel: uses PowerShell on Windows, `screencapture` on macOS (requires Screen Recording permission) and ImageMagick `import` or `gnome-screenshot` on Linux (X11; Wayland compositors may block direct screen capture).
- The repository ships the compiled React UI in `ui/`; localization and extra panels live in `ui/theta-enhance.js`, `ui/i18n-data.js` and `ui/theta-panels.js`.
- Non-English translations are machine-assisted; English is the default and manually reviewed.
- The built-in browser is a borderless system-webview surface (WebView2 / WebKitGTK / WKWebView) docked over the right-side panel; one browser view at a time. `localhost` previews and external HTTP(S) pages are supported.
- The legacy workbench terminal tab is line-oriented; the interactive terminal panel is a full PTY session (ConPTY on Windows, POSIX PTY on Linux and macOS).
- The automated Playwright end-to-end suite drives WebView2 on Windows; Linux and macOS are covered by the CI build, clippy and unit-test job.

## 11 / License

MIT. See [LICENSE](LICENSE).

---

<p align="center">
  <sub>MENTETIQ · PROJECTS &amp; TOOLS BY SYNT2X · SMALL TOOLS, VISIBLE RESULTS.</sub>
</p>
