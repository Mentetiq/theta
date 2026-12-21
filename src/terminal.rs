#[cfg(windows)]
use crate::tools::ensure_shell_helper;
use crate::tools::kill_process_tree;
use crate::util::now_ms;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::watch;

fn running() -> &'static Mutex<HashMap<String, watch::Sender<bool>>> {
    static MAP: OnceLock<Mutex<HashMap<String, watch::Sender<bool>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn terminal_run(input: &Value) -> Value {
    let execution_id = input
        .get("executionId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let workspace = input
        .get("workspace")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let command = input
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if execution_id.is_empty() {
        return json!({ "ok": false, "error": "Некорректный идентификатор команды." });
    }
    if command.is_empty() {
        return json!({ "ok": false, "error": "Введите команду." });
    }
    if !std::path::Path::new(&workspace).is_dir() {
        return json!({ "ok": false, "error": "Рабочая папка проекта недоступна." });
    }
    let (abort_tx, mut abort_rx) = watch::channel(false);
    running()
        .lock()
        .unwrap()
        .insert(execution_id.clone(), abort_tx);
    tokio::spawn(async move {
        let started = now_ms();
        #[cfg(windows)]
        let mut cmd = {
            let helper = match ensure_shell_helper() {
                Ok(h) => h,
                Err(e) => {
                    running().lock().unwrap().remove(&execution_id);
                    crate::emit(
                        json!({ "type": "terminal:exit", "executionId": execution_id, "code": Value::Null, "durationMs": now_ms() - started, "error": e }),
                    );
                    return;
                }
            };
            let mut c = tokio::process::Command::new("powershell.exe");
            c.args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&helper)
            .env("THETA_SHELL_COMMAND", &command);
            c.creation_flags(0x08000000);
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let shell = crate::util::unix_shell();
            let mut c = tokio::process::Command::new(shell);
            if shell.ends_with("bash") {
                c.args(["-lc", &command]);
            } else {
                c.args(["-c", &command]);
            }
            c
        };
        cmd.current_dir(&workspace)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                running().lock().unwrap().remove(&execution_id);
                crate::emit(
                    json!({ "type": "terminal:exit", "executionId": execution_id, "code": Value::Null, "durationMs": now_ms() - started, "error": format!("Не удалось запустить оболочку: {e}") }),
                );
                return;
            }
        };
        let pid = child.id().unwrap_or(0);
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let eid_out = execution_id.clone();
        let out_task = tokio::spawn(async move {
            if let Some(pipe) = stdout {
                let mut lines = BufReader::new(pipe).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    crate::emit(
                        json!({ "type": "terminal:data", "executionId": eid_out, "stream": "stdout", "text": format!("{line}\n") }),
                    );
                }
            }
        });
        let eid_err = execution_id.clone();
        let err_task = tokio::spawn(async move {
            if let Some(pipe) = stderr {
                let mut lines = BufReader::new(pipe).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    crate::emit(
                        json!({ "type": "terminal:data", "executionId": eid_err, "stream": "stderr", "text": format!("{line}\n") }),
                    );
                }
            }
        });
        let status = tokio::select! {
            s = child.wait() => s.ok(),
            _ = abort_rx.changed() => {
                if pid != 0 { kill_process_tree(pid).await; }
                let _ = child.kill().await;
                let _ = child.wait().await;
                None
            }
        };
        let _ = out_task.await;
        let _ = err_task.await;
        let duration = now_ms() - started;
        let (code, error) = match status {
            Some(st) => (
                st.code().map(|c| json!(c)).unwrap_or(Value::Null),
                Value::Null,
            ),
            None => (Value::Null, Value::Null),
        };
        running().lock().unwrap().remove(&execution_id);
        crate::emit(
            json!({ "type": "terminal:exit", "executionId": execution_id, "code": code, "durationMs": duration, "error": error }),
        );
    });
    json!({ "ok": true })
}

pub fn terminal_stop(execution_id: &str) {
    if let Some(tx) = running().lock().unwrap().get(execution_id) {
        let _ = tx.send(true);
    }
}

pub fn stop_all_terminals() {
    let st = running().lock().unwrap();
    for tx in st.values() {
        let _ = tx.send(true);
    }
}
