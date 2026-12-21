use crate::store;
use crate::util::now_ms;
use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::{
    Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

const BROWSER_LABEL: &str = "theta-browser";

#[derive(Clone)]
struct BrowserState {
    url: String,
    title: String,
    loading: bool,
    visible: bool,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Default for BrowserState {
    fn default() -> Self {
        Self {
            url: String::new(),
            title: String::new(),
            loading: false,
            visible: false,
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        }
    }
}

fn browser_state() -> &'static Mutex<BrowserState> {
    static STATE: OnceLock<Mutex<BrowserState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(BrowserState::default()))
}

fn snapshot() -> Value {
    let st = browser_state()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    json!({
        "url": st.url,
        "title": st.title,
        "loading": st.loading,
        "visible": st.visible,
    })
}

pub fn normalize_url(input: &str) -> Result<String, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("Введите адрес страницы.".into());
    }
    if raw.eq_ignore_ascii_case("about:blank") {
        return Ok("about:blank".into());
    }
    let candidate = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else if raw.starts_with("localhost")
        || raw.starts_with("127.")
        || raw.starts_with("0.0.0.0")
        || raw.starts_with("[::1]")
        || raw.starts_with("192.168.")
        || raw.starts_with("10.")
    {
        format!("http://{raw}")
    } else {
        format!("https://{raw}")
    };
    let parsed =
        reqwest::Url::parse(&candidate).map_err(|_| "Некорректный адрес страницы.".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Поддерживаются только http:// и https:// адреса.".into());
    }
    let host = parsed
        .host_str()
        .unwrap_or("")
        .trim_start_matches('[')
        .trim_end_matches(']');
    if crate::tools::blocked_fetch_hostname(host)
        || host
            .parse::<std::net::IpAddr>()
            .map(crate::tools::ip_is_blocked)
            .unwrap_or(false)
    {
        return Err("Доступ к служебным metadata-адресам запрещён.".into());
    }
    Ok(parsed.to_string())
}

fn screen_rect(st: &BrowserState) -> (PhysicalPosition<i32>, PhysicalSize<u32>) {
    let mut ox = 0.0;
    let mut oy = 0.0;
    let mut scale = 1.0;
    let mut logical_w = 1440.0;
    let mut logical_h = 900.0;
    if let Some(app) = crate::APP.get() {
        if let Some(main) = app.get_window("main") {
            if let Ok(p) = main.outer_position() {
                ox = p.x as f64;
                oy = p.y as f64;
            }
            scale = main.scale_factor().unwrap_or(1.0);
            if let Ok(size) = main.inner_size() {
                logical_w = size.width as f64 / scale;
                logical_h = size.height as f64 / scale;
            }
        }
    }
    // Unset bounds -> dock to the right side of the main window (same geometry as the side pane).
    let (lx, ly, lw, lh) = if st.width < 80.0 || st.height < 80.0 {
        let w = (logical_w * 0.44)
            .clamp(380.0, 620.0)
            .min((logical_w - 80.0).max(280.0));
        let h = (logical_h - 40.0).max(200.0);
        (logical_w - w, 40.0, w, h)
    } else {
        (st.x.max(0.0), st.y.max(0.0), st.width, st.height)
    };
    let x = ox + lx * scale;
    let y = oy + ly * scale;
    let w = (lw * scale).max(120.0) as u32;
    let h = (lh * scale).max(120.0) as u32;
    (
        PhysicalPosition::new(x.round() as i32, y.round() as i32),
        PhysicalSize::new(w, h),
    )
}

fn ensure_webview(url: &str) -> Result<(), String> {
    let app = crate::APP
        .get()
        .ok_or_else(|| "Приложение ещё не готово.".to_string())?
        .clone();
    if app.get_webview_window(BROWSER_LABEL).is_some() {
        return Ok(());
    }
    let (pos, size) = {
        let mut st = browser_state()
            .lock()
            .map_err(|_| "Браузер недоступен.".to_string())?;
        st.url = url.to_string();
        st.loading = true;
        st.visible = true;
        screen_rect(&st)
    };
    let parsed =
        reqwest::Url::parse(url).map_err(|_| "Некорректный адрес страницы.".to_string())?;
    // Build the browser window on a worker thread so the IPC/event loop never blocks.
    std::thread::spawn(move || {
        let builder = WebviewWindowBuilder::new(&app, BROWSER_LABEL, WebviewUrl::External(parsed))
            .title("Theta Browser")
            .decorations(false)
            .resizable(false)
            .skip_taskbar(true)
            .inner_size(size.width as f64, size.height as f64)
            .position(pos.x as f64, pos.y as f64);
        if let Ok(win) = builder.build() {
            let _ = win.show();
        }
    });
    Ok(())
}

fn get_browser() -> Option<WebviewWindow> {
    crate::APP
        .get()
        .and_then(|app| app.get_webview_window(BROWSER_LABEL))
}

pub async fn open_command(url: &str) -> Result<Value, String> {
    let url = normalize_url(url)?;
    let existed = crate::APP
        .get()
        .and_then(|app| app.get_webview(BROWSER_LABEL))
        .is_some();
    if existed {
        if let Some(webview) = get_browser() {
            let parsed = reqwest::Url::parse(&url).map_err(|e| e.to_string())?;
            std::thread::spawn(move || {
                let _ = webview.show();
                let _ = webview.navigate(parsed);
            });
            if let Ok(mut st) = browser_state().lock() {
                st.url = url.clone();
                st.visible = true;
                st.loading = true;
            }
        }
    } else {
        ensure_webview(&url)?;
    }
    Ok(snapshot())
}

pub async fn navigate_command(url: &str) -> Result<Value, String> {
    let url = normalize_url(url)?;
    let existed = crate::APP
        .get()
        .and_then(|app| app.get_webview(BROWSER_LABEL))
        .is_some();
    if existed {
        if let Some(webview) = get_browser() {
            let parsed = reqwest::Url::parse(&url).map_err(|e| e.to_string())?;
            std::thread::spawn(move || {
                let _ = webview.show();
                let _ = webview.navigate(parsed);
            });
            if let Ok(mut st) = browser_state().lock() {
                st.url = url.clone();
                st.visible = true;
                st.loading = true;
            }
        }
    } else {
        ensure_webview(&url)?;
    }
    Ok(snapshot())
}

pub fn set_bounds_command(input: &Value) -> Result<Value, String> {
    let num = |key: &str, def: f64| {
        input
            .get(key)
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite())
            .unwrap_or(def)
    };
    let mut st = browser_state()
        .lock()
        .map_err(|_| "Браузер недоступен.".to_string())?;
    st.x = num("x", st.x).max(0.0);
    st.y = num("y", st.y).max(0.0);
    st.width = num("width", st.width).clamp(80.0, 8000.0);
    st.height = num("height", st.height).clamp(80.0, 8000.0);
    if let Some(visible) = input.get("visible").and_then(|v| v.as_bool()) {
        st.visible = visible;
    }
    // Bounds are stored and used when the browser window is created. Moving an
    // existing WebView2 top-level window from an IPC handler can deadlock on Windows,
    // so the window keeps its size/position after creation.
    Ok(snapshot())
}

pub fn close_command() -> Value {
    if let Ok(mut st) = browser_state().lock() {
        st.visible = false;
    }
    std::thread::spawn(|| {
        if let Some(webview) = get_browser() {
            let _ = webview.hide();
        }
    });
    snapshot()
}

async fn eval_in_page(js: &str) -> Result<String, String> {
    let webview = get_browser().ok_or_else(|| {
        "Встроенный браузер ещё не открыт. Сначала вызови browser_open.".to_string()
    })?;
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let tx = std::sync::Arc::new(std::sync::Mutex::new(Some(tx)));
    let script = js.to_string();
    std::thread::spawn(move || {
        let _ = webview.eval_with_callback(script, move |value| {
            if let Ok(mut guard) = tx.lock() {
                if let Some(sender) = guard.take() {
                    let _ = sender.send(value);
                }
            }
        });
    });
    match tokio::time::timeout(Duration::from_secs(12), rx).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(_)) => Err("Страница не вернула результат скрипта.".into()),
        Err(_) => Err("Страница не ответила на скрипт за 12 с.".into()),
    }
}

fn parse_js_result(raw: &str) -> Result<Value, String> {
    let direct: Value =
        serde_json::from_str(raw).map_err(|_| "Некорректный ответ страницы.".to_string())?;
    if let Some(s) = direct.as_str() {
        if let Ok(inner) = serde_json::from_str::<Value>(s) {
            return Ok(inner);
        }
    }
    Ok(direct)
}

pub fn state_value() -> Value {
    snapshot()
}

pub async fn back_command() -> Result<Value, String> {
    if get_browser().is_none() {
        return Ok(snapshot());
    }
    let _ = eval_in_page("history.back(); true").await?;
    Ok(snapshot())
}

pub async fn forward_command() -> Result<Value, String> {
    if get_browser().is_none() {
        return Ok(snapshot());
    }
    let _ = eval_in_page("history.forward(); true").await?;
    Ok(snapshot())
}

pub fn reload_command() -> Result<Value, String> {
    if let Some(webview) = get_browser() {
        std::thread::spawn(move || {
            let _ = webview.reload();
        });
        if let Ok(mut st) = browser_state().lock() {
            st.loading = true;
        }
    }
    Ok(snapshot())
}

pub async fn stop_command() -> Result<Value, String> {
    if get_browser().is_some() {
        let _ = eval_in_page("window.stop(); true").await?;
        if let Ok(mut st) = browser_state().lock() {
            st.loading = false;
        }
    }
    Ok(snapshot())
}

// ---------------------------------------------------------------------------
// Agent tools

fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

async fn tool_open(args: &Value) -> (String, bool) {
    let url = args
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    match open_command(url).await {
        Ok(_) => {
            tokio::time::sleep(Duration::from_millis(900)).await;
            let st = snapshot();
            let title = st["title"].as_str().unwrap_or("");
            let current = st["url"].as_str().unwrap_or(url);
            (
                format!(
                    "Opened in the built-in browser: {current}{}",
                    if title.is_empty() {
                        String::new()
                    } else {
                        format!(" — {title}")
                    }
                ),
                false,
            )
        }
        Err(e) => (e, true),
    }
}

async fn tool_read(args: &Value) -> (String, bool) {
    if get_browser().is_none() {
        return (
            "Встроенный браузер ещё не открыт. Сначала вызови browser_open.".into(),
            true,
        );
    }
    let selector = args
        .get("selector")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let max_chars = args
        .get("max_chars")
        .and_then(|v| v.as_i64())
        .unwrap_or(12_000)
        .clamp(1000, 30_000) as usize;
    let sel_js = selector
        .as_deref()
        .map(js_str)
        .unwrap_or_else(|| "null".to_string());
    let js = format!(
        r#"(() => {{
  const sel = {sel_js};
  const max = {max_chars};
  let root = document.body;
  let links = [];
  if (sel) {{
    const el = document.querySelector(sel);
    if (!el) return {{ ok: false, error: 'Element not found: ' + sel }};
    root = el;
  }} else {{
    links = Array.from(document.querySelectorAll('a[href]')).slice(0, 60).map(a => ({{
      text: (a.innerText || a.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 80),
      href: a.href
    }})).filter(x => x.text);
  }}
  const text = ((root && (root.innerText || root.textContent)) || '').replace(/\n{{3,}}/g, '\n\n').trim();
  return {{
    ok: true,
    title: document.title,
    url: location.href,
    text: text.slice(0, max),
    truncated: text.length > max,
    links
  }};
}})()"#
    );
    match eval_in_page(&js)
        .await
        .and_then(|raw| parse_js_result(&raw))
    {
        Ok(v) => {
            if v["ok"].as_bool() != Some(true) {
                return (
                    format!(
                        "Browser read failed: {}",
                        v["error"].as_str().unwrap_or("unknown error")
                    ),
                    true,
                );
            }
            let mut out = format!(
                "URL: {}\nTitle: {}\n\n{}",
                v["url"].as_str().unwrap_or(""),
                v["title"].as_str().unwrap_or(""),
                v["text"].as_str().unwrap_or("")
            );
            if v["truncated"].as_bool() == Some(true) {
                out.push_str("\n… [text truncated]");
            }
            if let Some(links) = v["links"].as_array() {
                if !links.is_empty() {
                    out.push_str("\n\nLinks:");
                    for l in links.iter().take(40) {
                        out.push_str(&format!(
                            "\n- {}: {}",
                            l["text"].as_str().unwrap_or(""),
                            l["href"].as_str().unwrap_or("")
                        ));
                    }
                }
            }
            (out, false)
        }
        Err(e) => (e, true),
    }
}

async fn tool_click(args: &Value) -> (String, bool) {
    if get_browser().is_none() {
        return (
            "Встроенный браузер ещё не открыт. Сначала вызови browser_open.".into(),
            true,
        );
    }
    let selector = args
        .get("selector")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if selector.is_empty() {
        return (
            "Укажи CSS-селектор элемента для клика (selector).".into(),
            true,
        );
    }
    let js = format!(
        r#"(() => {{
  const el = document.querySelector({sel});
  if (!el) return {{ ok: false, error: 'Element not found: ' + {sel} }};
  el.scrollIntoView({{ block: 'center', inline: 'center' }});
  if (el.focus) el.focus();
  el.click();
  return {{ ok: true, tag: el.tagName.toLowerCase(), text: ((el.innerText || el.value || el.getAttribute('aria-label') || '') + '').trim().slice(0, 200) }};
}})()"#,
        sel = js_str(selector)
    );
    let res = match eval_in_page(&js)
        .await
        .and_then(|raw| parse_js_result(&raw))
    {
        Ok(v) => v,
        Err(e) => return (e, true),
    };
    if res["ok"].as_bool() != Some(true) {
        return (
            format!(
                "Browser click failed: {}",
                res["error"].as_str().unwrap_or("unknown error")
            ),
            true,
        );
    }
    tokio::time::sleep(Duration::from_millis(450)).await;
    let st = snapshot();
    (
        format!(
            "Clicked <{}> «{}». Current page: {}",
            res["tag"].as_str().unwrap_or("element"),
            res["text"].as_str().unwrap_or(""),
            st["url"].as_str().unwrap_or("")
        ),
        false,
    )
}

async fn tool_type(args: &Value) -> (String, bool) {
    if get_browser().is_none() {
        return (
            "Встроенный браузер ещё не открыт. Сначала вызови browser_open.".into(),
            true,
        );
    }
    let selector = args
        .get("selector")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
    if selector.is_empty() {
        return ("Укажи CSS-селектор поля ввода (selector).".into(), true);
    }
    let submit = args
        .get("submit")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let js = format!(
        r#"(() => {{
  const el = document.querySelector({sel});
  if (!el) return {{ ok: false, error: 'Element not found: ' + {sel} }};
  const value = {text};
  el.scrollIntoView({{ block: 'center' }});
  if (el.focus) el.focus();
  const tag = el.tagName.toLowerCase();
  if (tag === 'input' || tag === 'textarea') {{
    const proto = tag === 'input' ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
    const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
    if (setter) setter.call(el, value); else el.value = value;
  }} else if (el.isContentEditable) {{
    el.textContent = value;
  }} else {{
    return {{ ok: false, error: 'Element is not editable: ' + tag }};
  }}
  el.dispatchEvent(new Event('input', {{ bubbles: true }}));
  el.dispatchEvent(new Event('change', {{ bubbles: true }}));
  if ({submit}) {{
    el.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true }}));
    el.dispatchEvent(new KeyboardEvent('keyup', {{ key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true }}));
    if (el.form && typeof el.form.requestSubmit === 'function') {{ try {{ el.form.requestSubmit(); }} catch (e) {{}} }}
  }}
  return {{ ok: true, tag }};
}})()"#,
        sel = js_str(selector),
        text = js_str(text),
        submit = if submit { "true" } else { "false" }
    );
    match eval_in_page(&js)
        .await
        .and_then(|raw| parse_js_result(&raw))
    {
        Ok(v) if v["ok"].as_bool() == Some(true) => {
            tokio::time::sleep(Duration::from_millis(450)).await;
            let st = snapshot();
            (
                format!(
                    "Typed into <{}> ({selector}). Current page: {}",
                    v["tag"].as_str().unwrap_or("field"),
                    st["url"].as_str().unwrap_or("")
                ),
                false,
            )
        }
        Ok(v) => (
            format!(
                "Browser type failed: {}",
                v["error"].as_str().unwrap_or("unknown error")
            ),
            true,
        ),
        Err(e) => (e, true),
    }
}

async fn tool_screenshot() -> (String, bool) {
    if get_browser().is_none() {
        return (
            "Встроенный браузер ещё не открыт. Сначала вызови browser_open.".into(),
            true,
        );
    }
    let Some(app) = crate::APP.get() else {
        return ("Приложение ещё не готово.".into(), true);
    };
    let Some(window) = app.get_window("main") else {
        return ("Главное окно не найдено.".into(), true);
    };
    let (origin_x, origin_y) = window
        .outer_position()
        .map(|p| (p.x as f64, p.y as f64))
        .unwrap_or((0.0, 0.0));
    let scale = window.scale_factor().unwrap_or(1.0);
    let (x, y, w, h) = {
        let Ok(st) = browser_state().lock() else {
            return ("Браузер недоступен.".into(), true);
        };
        (st.x, st.y, st.width, st.height)
    };
    let px = (origin_x + x * scale).round().max(0.0) as i64;
    let py = (origin_y + y * scale).round().max(0.0) as i64;
    let pw = (w * scale).round().max(1.0) as i64;
    let ph = (h * scale).round().max(1.0) as i64;
    let dir = std::path::PathBuf::from(store::data_dir()).join("screenshots");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join(format!("browser-{}.png", now_ms()));
    let path_str = file.to_string_lossy().to_string();
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "Add-Type -AssemblyName System.Drawing; Add-Type -AssemblyName System.Windows.Forms; $bmp = New-Object System.Drawing.Bitmap({pw}, {ph}); $g = [System.Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen({px}, {py}, 0, 0, $bmp.Size); $bmp.Save('{}', [System.Drawing.Imaging.ImageFormat]::Png); $g.Dispose(); $bmp.Dispose()",
            path_str.replace('\'', "''")
        );
        let output = tokio::process::Command::new("powershell.exe")
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &script,
            ])
            .output()
            .await;
        match output {
            Ok(out) if out.status.success() && file.is_file() => {
                (format!("Browser screenshot saved: {path_str}"), false)
            }
            Ok(out) => (
                format!(
                    "Screenshot failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                        .trim()
                        .chars()
                        .take(300)
                        .collect::<String>()
                ),
                true,
            ),
            Err(e) => (format!("Screenshot failed: {e}"), true),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let rect = format!("-R{px},{py},{pw},{ph}");
        let output = tokio::process::Command::new("screencapture")
            .args(["-x", &rect, &path_str])
            .output()
            .await;
        match output {
            Ok(out) if out.status.success() && file.is_file() => {
                (format!("Browser screenshot saved: {path_str}"), false)
            }
            Ok(out) => (
                format!(
                    "Screenshot failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                        .trim()
                        .chars()
                        .take(300)
                        .collect::<String>()
                ),
                true,
            ),
            Err(e) => (format!("Screenshot failed: {e}"), true),
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let crop = format!("{pw}x{ph}+{px}+{py}");
        let attempt = tokio::process::Command::new("import")
            .args(["-window", "root", "-crop", &crop, &path_str])
            .output()
            .await;
        if matches!(&attempt, Ok(out) if out.status.success() && file.is_file()) {
            (format!("Browser screenshot saved: {path_str}"), false)
        } else {
            let fallback = tokio::process::Command::new("gnome-screenshot")
                .args(["-f", &path_str])
                .output()
                .await;
            match fallback {
                Ok(out) if out.status.success() && file.is_file() => {
                    (format!("Browser screenshot saved: {path_str}"), false)
                }
                Ok(out) => (
                    format!(
                        "Screenshot failed (install ImageMagick 'import' or gnome-screenshot): {}",
                        String::from_utf8_lossy(&out.stderr)
                            .trim()
                            .chars()
                            .take(300)
                            .collect::<String>()
                    ),
                    true,
                ),
                Err(e) => (
                    format!(
                        "Screenshot failed (install ImageMagick 'import' or gnome-screenshot): {e}"
                    ),
                    true,
                ),
            }
        }
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = (&path_str, px, py, pw, ph);
        (
            "Browser screenshots are not supported on this platform.".to_string(),
            true,
        )
    }
}

pub async fn run_agent_tool(name: &str, args: &Value) -> Option<(String, bool)> {
    match name {
        "browser_open" => Some(tool_open(args).await),
        "browser_read" => Some(tool_read(args).await),
        "browser_click" => Some(tool_click(args).await),
        "browser_type" => Some(tool_type(args).await),
        "browser_screenshot" => Some(tool_screenshot().await),
        _ => None,
    }
}

pub fn is_browser_tool(name: &str) -> bool {
    matches!(
        name,
        "browser_open" | "browser_read" | "browser_click" | "browser_type" | "browser_screenshot"
    )
}
