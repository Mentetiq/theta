use chrono::Utc;
use uuid::Uuid;

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

pub fn date_ymd() -> String {
    Utc::now().format("%Y-%m-%d").to_string()
}

pub fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

pub fn home_dir() -> String {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string())
}

pub fn app_data_dir() -> String {
    if let Ok(v) = std::env::var("THETA_USER_DATA") {
        if !v.trim().is_empty() {
            return v.trim().to_string();
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let portable = dir.join("Theta-data");
            if portable.join(".portable").is_file() {
                return portable.to_string_lossy().to_string();
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var("APPDATA").unwrap_or_else(|_| home_dir());
        format!("{base}\\Theta")
    }
    #[cfg(target_os = "macos")]
    {
        format!("{}/Library/Application Support/Theta", home_dir())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let base = std::env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| format!("{}/.config", home_dir()));
        format!("{}/Theta", base.trim_end_matches('/'))
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        format!("{}/Theta", home_dir())
    }
}

/// OS name in the shape the UI expects (`win32`, `darwin`, `linux`, ...).
pub fn platform_os() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
}

/// Name of the system webview engine for the About dialog.
pub fn webview_engine() -> &'static str {
    if cfg!(target_os = "windows") {
        "WebView2"
    } else if cfg!(target_os = "macos") {
        "WKWebView"
    } else {
        "WebKitGTK"
    }
}

/// Open a file or directory in the OS file manager / default app.
pub fn open_path(path: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer.exe");
        c.arg(path);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(path);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path);
        c
    };
    #[cfg(not(any(unix, target_os = "windows")))]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer.exe");
        c.arg(path);
        c
    };
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Interactive login shell used by the PTY terminal panel.
pub fn default_shell() -> String {
    #[cfg(target_os = "windows")]
    {
        "powershell.exe".to_string()
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty() && std::path::Path::new(s).exists())
            .unwrap_or_else(|| {
                if std::path::Path::new("/bin/bash").exists() {
                    "/bin/bash".to_string()
                } else {
                    "/bin/sh".to_string()
                }
            })
    }
}

/// Non-interactive shell for `run_command` / custom bridges on Unix.
#[cfg(not(target_os = "windows"))]
pub fn unix_shell() -> &'static str {
    if std::path::Path::new("/bin/bash").exists() {
        "/bin/bash"
    } else {
        "/bin/sh"
    }
}

pub fn valid_dir(p: &str) -> bool {
    std::path::Path::new(p).is_dir()
}

/// True when the URL points to localhost / loopback / a private network address.
pub fn is_local_or_private_url(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url.trim()) else {
        return false;
    };
    let Some(raw_host) = u.host_str() else {
        return false;
    };
    let host = raw_host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
            }
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
    }
    false
}

/// Require HTTPS for remote providers; plain HTTP is allowed only on local/private networks.
pub fn validate_api_base_url(url: &str) -> Result<(), String> {
    let Ok(u) = reqwest::Url::parse(url.trim()) else {
        return Err("Укажите корректный http(s)-адрес.".into());
    };
    match u.scheme() {
        "https" => Ok(()),
        "http" if is_local_or_private_url(url) => Ok(()),
        "http" => Err(
            "Для внешнего адреса используйте https:// — http:// разрешён только для localhost и локальной сети."
                .into(),
        ),
        _ => Err("Поддерживаются только http:// и https:// адреса.".into()),
    }
}

/// True when two URLs share scheme, host and effective port.
pub fn same_origin(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (reqwest::Url::parse(a.trim()), reqwest::Url::parse(b.trim())) else {
        return false;
    };
    ua.scheme().eq_ignore_ascii_case(ub.scheme())
        && ua.host_str().map(|h| h.to_ascii_lowercase())
            == ub.host_str().map(|h| h.to_ascii_lowercase())
        && ua.port_or_known_default() == ub.port_or_known_default()
}

/// Replace known secrets and token-shaped substrings before showing/logging text.
pub fn redact_secrets(text: &str, known: &[&str]) -> String {
    let mut out = text.to_string();
    for secret in known {
        let secret = secret.trim();
        if secret.len() >= 6 {
            out = out.replace(secret, "[REDACTED]");
        }
    }
    static PATTERNS: std::sync::OnceLock<Vec<(regex::Regex, &'static str)>> =
        std::sync::OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        vec![
            (
                regex::Regex::new(r"(?i)(bearer\s+)[A-Za-z0-9._\-]{8,}").unwrap(),
                "${1}[REDACTED]",
            ),
            (
                regex::Regex::new(r"\bsk-[A-Za-z0-9_\-]{8,}").unwrap(),
                "[REDACTED]",
            ),
            (
                regex::Regex::new(r"\bAIza[0-9A-Za-z_\-]{12,}").unwrap(),
                "[REDACTED]",
            ),
            (
                regex::Regex::new(r"\bgsk_[A-Za-z0-9]{8,}").unwrap(),
                "[REDACTED]",
            ),
            (
                regex::Regex::new(r"\bxai-[A-Za-z0-9_\-]{8,}").unwrap(),
                "[REDACTED]",
            ),
            (
                regex::Regex::new(
                    r#"(?i)([?&](?:key|api_key|apikey|access_token|token)=)[^&\s"']+"#,
                )
                .unwrap(),
                "${1}[REDACTED]",
            ),
        ]
    });
    for (re, replacement) in patterns {
        out = re.replace_all(&out, *replacement).to_string();
    }
    out
}

/// Best-effort owner-only permissions for files with secrets on Unix.
pub fn restrict_file(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Best-effort owner-only permissions for the app data directory on Unix.
pub fn restrict_dir(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

pub fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_url_origins() {
        assert!(same_origin(
            "https://api.openai.com/v1",
            "https://api.openai.com/v1/chat/completions"
        ));
        assert!(!same_origin(
            "https://api.openai.com/v1",
            "http://api.openai.com/v1"
        ));
        assert!(!same_origin(
            "https://api.openai.com/v1",
            "https://evil.example"
        ));
    }

    #[test]
    fn redacts_known_and_token_shaped_secrets() {
        let text =
            "HTTP 401: Incorrect API key provided: sk-live-1234567890 (key2=Sup3rSecretValue)";
        let out = redact_secrets(text, &["Sup3rSecretValue"]);
        assert!(!out.contains("sk-live-1234567890"));
        assert!(!out.contains("Sup3rSecretValue"));
        assert!(out.contains("[REDACTED]"));
    }
}
