<div align="center">
  <img src="docs/banner.svg?v=4" alt="Theta — AI coding agent for Windows by Mentetiq" width="100%" />
</div>

<p align="center">
  <img src="docs/badges/platform.svg?v=2" alt="Windows · WebView2" />
  <img src="docs/badges/stack.svg?v=2" alt="Rust · Tauri 2" />
  <img src="docs/badges/languages.svg?v=2" alt="13 languages · English default" />
  <img src="docs/badges/tests.svg?v=2" alt="21 tests · Clippy · E2E" />
  <img src="docs/badges/license.svg?v=2" alt="MIT" />
</p>

<p align="center">
  <a href="https://github.com/Mentetiq/theta/releases/latest"><img src="docs/badges/download.svg?v=2" alt="Download Theta.exe" /></a>
</p>

## 01 / About

**Theta** is a native Windows AI coding agent written in Rust (Tauri 2 + WebView2) and shipped as a single portable `.exe`.
It reads and edits your project, runs PowerShell commands with approvals, connects to models and tools, and keeps everything you need on the right side of the window — files, changes, editor, interactive terminal and browser.

Part of the **Mentetiq** ecosystem: small, sharp software that does one job well.

## 02 / Install

> **TL;DR** — download `Theta.exe`, run it, done. No installer, no Node.js, no Electron, no runtime folders.

### Option A — download the ready build

1. Open **[Releases → latest](https://github.com/Mentetiq/theta/releases/latest)** and download **`Theta.exe`** (or grab [`Theta.exe`](Theta.exe) straight from the repository).
2. Run `Theta.exe`. The app is portable: settings live in `%APPDATA%\Theta`.
3. If Windows SmartScreen appears: **More info → Run anyway** (the build is not code-signed).
4. On first launch Theta checks for a running **OpenCode** service and connects automatically. No OpenCode? Open **Settings → Providers**, pick a preset (OpenAI, Anthropic, Gemini, OpenRouter, DeepSeek, Groq, Mistral, xAI, Ollama…) and paste an API key — or use a local Ollama model for free.

**Requirements**

| | |
| :--- | :--- |
| OS | Windows 11 or Windows 10 (x64) |
| Runtime | WebView2 Runtime — preinstalled on Windows 11 and current Windows 10 (Edge) |
| Internet | Needed for cloud models; local Ollama and local bridges work offline |
| Disk | One `Theta.exe`, ~7 MB |

### Option B — build from source

You need Rust (stable, MSVC toolchain) and Windows. Node.js is **not** needed to build the app.

```powershell
git clone https://github.com/Mentetiq/theta.git
cd theta
cargo build --release
# result: target\release\theta.exe
```

Optional checks:

```powershell
cargo test
cargo clippy --all-targets --all-features -- -D warnings
cd tests; npm install; npm test   # Playwright + WebView2 CDP end-to-end test
```

## 03 / Quick start

1. **Open a project** — choose a folder in the title bar.
2. **Pick a model** — OpenCode bridge, a provider preset, Ollama or your own CLI bridge.
3. **Describe the task** — Theta reads files, edits them, runs commands with approval and verifies the result.

Right-side workspace and shortcuts:

| Panel | Shortcut | What it does |
| :--- | :--- | :--- |
| Files / Changes / Editor | `Ctrl + Shift + B` | Project tree, unified diffs with revert, CodeMirror editor |
| Interactive terminal | `Ctrl + Backquote` | Real ConPTY PowerShell in xterm.js, multi-tab, persistent `cd` |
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
- `run_command` — PowerShell, timeout, process-tree stop, approvals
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
- Search, `@name` mentions, archive on delete (`%APPDATA%\Theta\skills-archive`), one-click reinstall

</td>
<td valign="top">

**Interface & safety**

- 13 languages, **English by default**; switch in Settings → Interface → Language
- 16 colour themes, light/dark/system, accent colours, density and font settings
- API keys encrypted with Windows DPAPI
- File tools confined to the workspace; approvals for commands, edits and MCP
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
  <code>RUST</code> &nbsp;·&nbsp; <code>TAURI 2</code> &nbsp;·&nbsp; <code>WEBVIEW2</code> &nbsp;·&nbsp; <code>XTERM.JS</code> &nbsp;·&nbsp; <code>CONPTY</code> &nbsp;·&nbsp; <code>MCP</code>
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
    store.rs                  settings, sessions, providers, skills, bridges, DPAPI
    agent.rs                  agent loop, approvals, queue, message editing
    llm.rs                    OpenAI/Anthropic/Gemini streaming, bridges, tool-call parser
    tools.rs                  file tools, grep, fetch_url, PowerShell, path safety
    mcp.rs                    MCP stdio + Streamable HTTP client and tool cache
    skills.rs                 SKILL.md discovery/parsing, archive and install
    browser.rs                built-in browser window and agent browser tools
    pty_terminal.rs           ConPTY interactive terminals (multi-tab)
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
  tests/                      e2e (Playwright + WebView2 CDP) and mock servers
  docs/                       banner, badges and screenshots
  Theta.exe                   ready-to-run release binary
```

## 08 / Configuration

| Path | Contents |
| :--- | :--- |
| `%APPDATA%\Theta\settings.json` | settings, providers, active model, language, theme, bridges, MCP servers |
| `%APPDATA%\Theta\sessions\*.json` | chat history and file-change diffs |
| `%APPDATA%\Theta\skills\` | Theta's own skills (including bundled `rust-qua`) |
| `%APPDATA%\Theta\skills-archive\` | deleted skills kept for one-click reinstall |
| `%APPDATA%\Theta\shell-helper.ps1` | PowerShell helper with UTF-8 defaults |
| `%APPDATA%\Theta\screenshots\` | browser screenshots saved by the agent |

API keys and the OpenCode bridge password are encrypted with Windows DPAPI and never returned to the UI.

## 09 / Verified

- `cargo fmt --check` — clean.
- `cargo clippy --all-targets --all-features -- -D warnings` — clean.
- `cargo test` — 21 unit tests (SKILL.md parser, path safety, HTML extraction, tool-call/bridge parsing, MCP SSE/names/schemas, DPAPI key round-trip, export file names).
- `tests/e2e.mjs` on the release binary via WebView2 CDP: provider setup, streaming chat, full tool loop with approvals and reverts, skills (`rust-qua` seeded, search, archive, one-click install, `@` mention, `load_skill` with resource file), languages (`en`/`de`/`ru`/`zh` and persistence), MCP probe/save/call, custom CLI bridge, chat export/import, files/terminal/network, OpenCode bridge, Responses fallback, HTTP 401 card, reasoning, abort, window controls.
- Interactive terminal checked separately: xterm.js panel renders a real PowerShell prompt, `Write-Output` appears in the terminal, second tab opens, 0 page errors.

## 10 / Limitations

- Windows only (WebView2, PowerShell, DPAPI, ConPTY).
- The repository ships the compiled React UI in `ui/`; localization and extra panels live in `ui/theta-enhance.js`, `ui/i18n-data.js` and `ui/theta-panels.js`.
- Non-English translations are machine-assisted; English is the default and manually reviewed.
- The built-in browser is a borderless WebView2 surface docked over the right-side panel; one browser view at a time. `localhost` previews and external HTTP(S) pages are supported.
- The legacy workbench terminal tab is line-oriented; the interactive terminal panel is a full ConPTY session.

## 11 / License

MIT. See [LICENSE](LICENSE).

---

<p align="center">
  <sub>MENTETIQ · PROJECTS &amp; TOOLS BY SYNT2X · SMALL TOOLS, VISIBLE RESULTS.</sub>
</p>
