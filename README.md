<div align="center">
  <img src="docs/banner.svg" alt="Theta — AI coding agent for Windows by Mentetiq" width="100%" />
</div>

## 01 / About

**Theta** is a native Windows AI coding agent written in Rust (Tauri 2 + WebView2) and shipped as a single portable `.exe`. It reads and edits your project, runs PowerShell commands with approvals, connects to models and tools, and keeps its workspace on the right side of the window — files, changes, editor, interactive terminal and browser.

Part of the **Mentetiq** ecosystem: small, sharp software that does one job well.

## 02 / Highlights

- **Models & providers.** OpenCode bridge in one click (no API key or Base URL), custom CLI bridges (`stdin`/`stdout`), OpenAI-compatible APIs with Chat Completions → Responses fallback, Anthropic Messages, Google Gemini, Ollama, `opencode.json` import, model discovery and brand icons.
- **Agent tools.** `read_file`, `list_files`, `grep`, `write_file`, `edit_file`, `run_command` (PowerShell with timeout and process-tree stop), `fetch_url`, `load_skill`, MCP tools, plus built-in browser tools (`browser_open`, `browser_read`, `browser_click`, `browser_type`, `browser_screenshot`).
- **Right-side workspace.** Files tree, unified-diff changes with revert, CodeMirror editor, and a real **interactive ConPTY terminal** (xterm.js, multiple tabs, persistent `cd`, colors, full-screen apps). Shortcuts: `Ctrl+Shift+B` files, `Ctrl+Backquote` terminal, `Ctrl+Shift+E` browser.
- **Real Agent Skills.** Discovers folders with `SKILL.md` (YAML `name`/`description` + Markdown) and bundled resources (`references/`, `scripts/`, `assets/`) in the project, home directories, Theta's skills folder and custom folders. Bundled `rust-qua` is preinstalled. Search, archive on delete (`%APPDATA%\Theta\skills-archive`), archive search and one-click reinstall.
- **MCP servers.** Local stdio and remote Streamable HTTP (JSON/SSE) with tool discovery, cache and approval flow.
- **Queue & message editing.** Queue messages while Theta is running; edit any user message to regenerate the answer and tool steps.
- **Chats & tokens.** Full chat export/import as JSON (no API keys), context ring, per-message token usage, reasoning blocks, error cards, stop mid-stream.
- **Languages & themes.** 13 interface languages with **English as default** (Русский, Español, Deutsch, Français, Português, Italiano, 中文, 日本語, 한국어, Türkçe, Українська, Polski), 16 colour themes, light/dark/system modes, accent colours and density/font/width settings.
- **Security.** API keys encrypted with Windows DPAPI, file tools restricted to the workspace, bounded HTTP and command output, approval prompts for commands, file edits and MCP.

## 03 / Screenshots

| Interface | Skills & archive |
| --- | --- |
| ![Interface](docs/screenshots/interface.png) | ![Skills](docs/screenshots/skills.png) |

## 04 / Quick start

Download **[`Theta.exe`](Theta.exe)** and run it — no installer, no runtime bundles. Windows 11 or Windows 10 with WebView2 Runtime.

Build from source (Rust stable, MSVC toolchain, Windows):

```powershell
cargo build --release
# target\release\theta.exe
```

## 05 / Stack

<p align="center">
  <code>RUST</code> &nbsp;·&nbsp; <code>TAURI 2</code> &nbsp;·&nbsp; <code>WEBVIEW2</code> &nbsp;·&nbsp; <code>XTERM.JS</code> &nbsp;·&nbsp; <code>CONPTY</code> &nbsp;·&nbsp; <code>MCP</code>
</p>

## 06 / Structure

```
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
  docs/                       banner and screenshots
  Theta.exe                   ready-to-run release binary
```

## 07 / Verified

- `cargo fmt --check` — clean.
- `cargo clippy --all-targets --all-features -- -D warnings` — clean.
- `cargo test` — 21 unit tests (SKILL.md parser, path safety, HTML extraction, tool-call/bridge parsing, MCP SSE/names/schemas, DPAPI key round-trip, export file names).
- `tests/e2e.mjs` on the release binary via WebView2 CDP: provider setup, streaming chat, full tool loop with approvals and reverts, skills (`rust-qua` seeded, search, archive, one-click install, `@` mention, `load_skill` with resource file), interface languages (`en`/`de`/`ru`/`zh` and persistence), MCP probe/save/call, custom CLI bridge, chat export/import, files/terminal/network, OpenCode bridge, Responses fallback, HTTP 401 card, reasoning, abort, window controls.
- Interactive terminal checked separately: xterm.js panel renders a real PowerShell prompt, `Write-Output` output appears in the terminal, second tab opens, 0 page errors.

Run the e2e test:

```powershell
cd tests
npm install
npm test
```

## 08 / Limitations

- Windows only (WebView2, PowerShell, DPAPI, ConPTY).
- The repository ships the compiled React UI in `ui/`; localization and extra panels live in `ui/theta-enhance.js`, `ui/i18n-data.js` and `ui/theta-panels.js`.
- Non-English translations are machine-assisted; English is the default and manually reviewed.
- The built-in browser is a borderless WebView2 window docked over the right-side panel; `localhost` previews and external HTTP(S) pages are supported. Limited to one browser view at a time.
- Terminal is line-oriented only in the legacy workbench tab; the interactive terminal panel is a full ConPTY session.

## 09 / License

MIT. See [LICENSE](LICENSE).

---

<p align="center">
  <sub>MENTETIQ · PROJECTS &amp; TOOLS BY SYNT2X · SMALL TOOLS, VISIBLE RESULTS.</sub>
</p>
