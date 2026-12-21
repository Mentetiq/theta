use crate::store;
use crate::util::now_ms;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::Emitter;

struct PtySession {
    master: Box<dyn MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
}

fn sessions() -> &'static Mutex<HashMap<String, PtySession>> {
    static MAP: OnceLock<Mutex<HashMap<String, PtySession>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn emit_pty(event: Value) {
    if let Some(app) = crate::APP.get() {
        let _ = app.emit("theta:pty", event);
    }
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn default_cwd() -> String {
    let settings = store::get_public_settings();
    if let Some(ws) = settings.get("lastWorkspace").and_then(|v| v.as_str()) {
        if std::path::Path::new(ws).is_dir() {
            return ws.to_string();
        }
    }
    if let Ok(ws) = std::env::var("THETA_WORKSPACE") {
        if std::path::Path::new(ws.trim()).is_dir() {
            return ws.trim().to_string();
        }
    }
    crate::util::home_dir()
}

pub fn create_command(input: &Value) -> Result<Value, String> {
    let id = input
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !valid_id(&id) {
        return Err("Некорректный идентификатор терминала.".into());
    }
    {
        let map = sessions()
            .lock()
            .map_err(|_| "Терминал недоступен.".to_string())?;
        if map.contains_key(&id) {
            return Ok(json!({ "ok": true, "id": id, "existing": true }));
        }
    }
    let cols = input
        .get("cols")
        .and_then(|v| v.as_u64())
        .unwrap_or(100)
        .clamp(20, 500) as u16;
    let rows = input
        .get("rows")
        .and_then(|v| v.as_u64())
        .unwrap_or(30)
        .clamp(4, 300) as u16;
    let cwd_arg = input
        .get("cwd")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let cwd = if !cwd_arg.is_empty() && std::path::Path::new(&cwd_arg).is_dir() {
        cwd_arg
    } else {
        default_cwd()
    };
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| format!("Не удалось создать PTY: {e}"))?;
    let shell = crate::util::default_shell();
    let mut cmd = if cfg!(windows) {
        let mut c = CommandBuilder::new(shell);
        c.args(["-NoLogo", "-NoProfile"]);
        c
    } else {
        CommandBuilder::new(shell)
    };
    if std::path::Path::new(&cwd).is_dir() {
        cmd.cwd(cwd);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("Не удалось запустить оболочку: {e}"))?;
    let killer = child.clone_killer();
    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("Не удалось открыть вывод PTY: {e}"))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|e| format!("Не удалось открыть ввод PTY: {e}"))?;
    let master = pair.master;
    drop(pair.slave);

    let session = PtySession {
        master,
        writer: Arc::new(Mutex::new(writer)),
        killer,
    };
    sessions()
        .lock()
        .map_err(|_| "Терминал недоступен.".to_string())?
        .insert(id.clone(), session);

    let thread_id = id.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let data = B64.encode(&buf[..n]);
                    emit_pty(json!({ "type": "data", "id": thread_id, "data": data }));
                }
            }
        }
        let code = child
            .wait()
            .ok()
            .map(|status| status.exit_code() as i64)
            .unwrap_or(-1);
        emit_pty(json!({ "type": "exit", "id": thread_id, "code": code }));
    });

    Ok(json!({ "ok": true, "id": id }))
}

pub fn write_command(id: &str, data: &str) -> Result<Value, String> {
    let writer = {
        let map = sessions()
            .lock()
            .map_err(|_| "Терминал недоступен.".to_string())?;
        let Some(session) = map.get(id) else {
            return Err("Терминал не найден.".into());
        };
        session.writer.clone()
    };
    let mut guard = writer
        .lock()
        .map_err(|_| "Терминал недоступен.".to_string())?;
    guard
        .write_all(data.as_bytes())
        .map_err(|e| format!("Не удалось записать в терминал: {e}"))?;
    guard.flush().ok();
    Ok(Value::Null)
}

pub fn resize_command(id: &str, cols: u64, rows: u64) -> Result<Value, String> {
    let cols = cols.clamp(20, 500) as u16;
    let rows = rows.clamp(4, 300) as u16;
    let map = sessions()
        .lock()
        .map_err(|_| "Терминал недоступен.".to_string())?;
    let Some(session) = map.get(id) else {
        return Ok(Value::Null);
    };
    session
        .master
        .resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| format!("Не удалось изменить размер терминала: {e}"))?;
    Ok(Value::Null)
}

pub fn kill_command(id: &str) -> Value {
    let removed = sessions().lock().ok().and_then(|mut map| map.remove(id));
    if let Some(mut session) = removed {
        let _ = session.killer.kill();
    }
    Value::Null
}

pub fn stop_all_pty() {
    let removed: Vec<PtySession> = sessions()
        .lock()
        .ok()
        .map(|mut map| map.drain().map(|(_, s)| s).collect())
        .unwrap_or_default();
    for mut session in removed {
        let _ = session.killer.kill();
    }
}

pub fn _now() -> i64 {
    now_ms()
}
