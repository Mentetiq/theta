use crate::tools::{run_shell_capture_input, ShellCapture};
use crate::util::now_ms;
use serde_json::{json, Value};
use tokio::sync::watch;

#[cfg(windows)]
fn platform_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(not(windows))]
fn platform_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Run a custom CLI bridge command. The prompt goes to stdin by default, or is
/// substituted for `{prompt}` when the command template contains it.
pub async fn run_bridge_command(
    command: &str,
    prompt: &str,
    workspace: &str,
    timeout_secs: u64,
    abort_rx: watch::Receiver<bool>,
) -> Result<String, String> {
    if command.trim().is_empty() {
        return Err("Команда моста не задана.".into());
    }
    let has_placeholder = command.contains("{prompt}");
    let final_cmd = if has_placeholder {
        command.replace("{prompt}", &platform_quote(prompt))
    } else {
        command.to_string()
    };
    let input = if has_placeholder {
        None
    } else {
        Some(prompt.to_string())
    };
    let cwd = if std::path::Path::new(workspace).is_dir() {
        workspace.to_string()
    } else {
        ".".to_string()
    };
    let cap: ShellCapture =
        run_shell_capture_input(&final_cmd, &cwd, timeout_secs, abort_rx, input).await?;
    if cap.aborted {
        return Err("__ABORTED__".into());
    }
    if cap.timed_out {
        return Err(format!(
            "Мост не ответил за {timeout_secs} с и был остановлен."
        ));
    }
    let stdout = cap.stdout.trim().to_string();
    let stderr = cap.stderr.trim().to_string();
    if let Some(code) = cap.exit_code {
        if code != 0 && stdout.is_empty() {
            let tail: String = if stderr.is_empty() {
                "без вывода".into()
            } else {
                stderr.chars().take(600).collect()
            };
            return Err(format!("Мост завершился с кодом {code}: {tail}"));
        }
    }
    if stdout.is_empty() {
        let tail: String = if stderr.is_empty() {
            String::new()
        } else {
            format!(" ({})", stderr.chars().take(400).collect::<String>())
        };
        return Err(format!("Мост вернул пустой ответ{tail}."));
    }
    let text = if stdout.chars().count() > 60_000 {
        stdout.chars().take(60_000).collect::<String>()
    } else {
        stdout
    };
    Ok(text)
}

pub async fn probe_custom_bridge(input: &Value) -> Value {
    let started = now_ms();
    let command = input
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if command.is_empty() {
        return json!({ "ok": false, "error": "Укажите команду моста.", "durationMs": 0 });
    }
    let workspace = crate::store::fallback_workspace();
    let (_tx, rx) = watch::channel(false);
    match run_bridge_command(&command, "ping", &workspace, 30, rx).await {
        Ok(output) => json!({
            "ok": true,
            "output": output.chars().take(1200).collect::<String>(),
            "durationMs": now_ms() - started,
        }),
        Err(e) => json!({ "ok": false, "error": e, "durationMs": now_ms() - started }),
    }
}
