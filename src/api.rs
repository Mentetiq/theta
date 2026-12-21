use crate::agent;
use crate::chat_transfer::{build_chats_export, export_file_name, import_chats_from_json};
use crate::mcp::{invalidate_mcp_cache, probe_server_value};
use crate::netcheck;
use crate::opencode_bridge::{connect_opencode_bridge, probe_opencode_bridge};
use crate::provider_config::{
    self, detect_ollama, fetch_provider_models, import_opencode, refresh_ollama,
};
use crate::store;
use crate::terminal;
use crate::tools;
use crate::util::{home_dir, now_ms, open_path, platform_os, valid_dir, webview_engine};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use tokio::sync::Notify;

pub static HYDRATED: AtomicBool = AtomicBool::new(false);
static HYDRATE_NOTIFY: OnceLock<Notify> = OnceLock::new();
static OLLAMA_CACHE: OnceLock<std::sync::Mutex<Value>> = OnceLock::new();

fn hydrate_notify() -> &'static Notify {
    HYDRATE_NOTIFY.get_or_init(Notify::new)
}

pub fn mark_hydrated(ollama: Value) {
    *OLLAMA_CACHE
        .get_or_init(|| std::sync::Mutex::new(Value::Null))
        .lock()
        .unwrap() = ollama;
    HYDRATED.store(true, Ordering::SeqCst);
    hydrate_notify().notify_waiters();
}

fn cached_ollama() -> Option<Value> {
    OLLAMA_CACHE.get().and_then(|m| {
        let v = m.lock().unwrap().clone();
        if v.is_null() {
            None
        } else {
            Some(v)
        }
    })
}

pub fn default_workspace_from_settings(settings: &Value) -> String {
    if let Some(lw) = settings["lastWorkspace"].as_str() {
        if valid_dir(lw) {
            return lw.to_string();
        }
    }
    if let Ok(env_ws) = std::env::var("THETA_WORKSPACE") {
        if valid_dir(env_ws.trim()) {
            return env_ws.trim().to_string();
        }
    }
    home_dir()
}

fn copy_dir_contents(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    let rd = std::fs::read_dir(src).map_err(|e| e.to_string())?;
    for entry in rd.flatten() {
        let from = entry.path();
        let name = entry.file_name();
        if name == ".portable" {
            continue;
        }
        let to = dst.join(&name);
        let ft = entry.file_type().map_err(|e| e.to_string())?;
        if ft.is_dir() {
            copy_dir_contents(&from, &to)?;
        } else if ft.is_file() {
            std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
            crate::util::restrict_file(&to);
        }
    }
    Ok(())
}

fn enable_portable_data() -> Result<Value, String> {
    let current = std::path::PathBuf::from(store::data_dir());
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_dir = exe
        .parent()
        .ok_or_else(|| "Не удалось определить папку приложения.".to_string())?;
    let dest = exe_dir.join("Theta-data");
    if dest == current {
        return Ok(json!({ "ok": true, "path": dest.to_string_lossy(), "already": true }));
    }
    if dest.exists() {
        let non_empty = std::fs::read_dir(&dest)
            .map(|mut rd| rd.next().is_some())
            .unwrap_or(false);
        if non_empty {
            return Err(format!(
                "Папка {} уже существует и не пуста. Удалите или переименуйте её и повторите.",
                dest.to_string_lossy()
            ));
        }
    }
    std::fs::create_dir_all(&dest).map_err(|e| format!("Не удалось создать папку данных: {e}"))?;
    crate::util::restrict_dir(&dest);
    copy_dir_contents(&current, &dest)?;
    std::fs::write(dest.join(".portable"), b"1").map_err(|e| e.to_string())?;
    crate::util::restrict_file(&dest.join(".portable"));
    Ok(json!({
        "ok": true,
        "path": dest.to_string_lossy(),
        "restartRequired": true,
    }))
}

fn empty_import(message: &str) -> Value {
    json!({
        "settings": store::get_public_settings(),
        "imported": 0,
        "titles": [],
        "summaries": store::list_sessions(),
        "warnings": [],
        "message": message,
    })
}

pub fn run_chat_import(text: &str) -> Result<Value, String> {
    if text.len() > 60_000_000 {
        return Err("Файл слишком большой для импорта (максимум ~60 МБ).".into());
    }
    let settings = store::get_public_settings();
    let fallback = default_workspace_from_settings(&settings);
    import_chats_from_json(text, &fallback)
}

async fn export_dialog(session_id: Option<String>) -> Value {
    let built = build_chats_export(session_id.as_deref());
    let (json_text, count, title) = match built {
        Ok(v) => v,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    let file_name = export_file_name(if session_id.is_some() {
        Some(title.as_deref().unwrap_or("chat"))
    } else {
        None
    });
    let dialog_title = if session_id.is_some() {
        "Экспорт чата Theta"
    } else {
        "Экспорт всех чатов Theta"
    };
    let picked = tauri::async_runtime::spawn_blocking(move || {
        rfd::FileDialog::new()
            .set_title(dialog_title)
            .set_file_name(&file_name)
            .add_filter("Чаты Theta (JSON)", &["json"])
            .save_file()
    })
    .await
    .ok()
    .flatten();
    let Some(path) = picked else {
        return json!({ "ok": false, "canceled": true });
    };
    match std::fs::write(&path, json_text) {
        Ok(_) => json!({ "ok": true, "path": path.to_string_lossy(), "count": count }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

async fn import_dialog() -> Result<Value, String> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        rfd::FileDialog::new()
            .set_title("Импорт чатов Theta")
            .add_filter("Чаты Theta (JSON)", &["json"])
            .add_filter("Все файлы", &["*"])
            .pick_file()
    })
    .await
    .ok()
    .flatten();
    let Some(path) = picked else {
        return Ok(empty_import("Импорт отменён."));
    };
    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    if meta.len() > 60_000_000 {
        return Err("Файл слишком большой для импорта (максимум ~60 МБ).".into());
    }
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("Не удалось прочитать файл: {e}"))?;
    run_chat_import(&text)
}

fn revert_change(session_id: &str, change_id: &str) -> Result<Value, String> {
    if agent::is_session_running(session_id) {
        return Err("Дождитесь завершения ответа Theta, затем отменяйте изменения.".into());
    }
    let Some(mut session) = store::load_session(session_id, true) else {
        return Err("Сессия не найдена.".into());
    };
    let workspace = session["workspace"].as_str().unwrap_or("").to_string();
    let changes = session["changes"].as_array().cloned().unwrap_or_default();
    let Some(idx) = changes.iter().position(|c| c["id"] == change_id) else {
        return Err("Изменение не найдено.".into());
    };
    let change = &changes[idx];
    if change.get("reverted").and_then(|v| v.as_bool()) == Some(true) {
        return Err("Это изменение уже отменено.".into());
    }
    let path = change["path"].as_str().unwrap_or("");
    let (abs, _) = tools::resolve_inside_workspace(&workspace, path)
        .map_err(|e| format!("Не удалось отменить изменение: {e}"))?;
    if change["before"].is_null() {
        if abs.exists() {
            if abs.is_dir() {
                return Err("Не удалось отменить изменение: путь является папкой.".into());
            }
            std::fs::remove_file(&abs)
                .map_err(|e| format!("Не удалось отменить изменение: {e}"))?;
        }
    } else {
        let before = change["before"].as_str().unwrap_or("");
        if let Some(parent) = abs.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Не удалось отменить изменение: {e}"))?;
        }
        std::fs::write(&abs, before.as_bytes())
            .map_err(|e| format!("Не удалось отменить изменение: {e}"))?;
    }
    let mut changes = changes;
    changes[idx]["reverted"] = json!(true);
    changes[idx]["revertedAt"] = json!(now_ms());
    session["changes"] = Value::Array(changes);
    store::save_session(&mut session);
    crate::emit(json!({ "type": "session:updated", "session": session }));
    Ok(session)
}

pub async fn handle_api(
    window: tauri::Window,
    cmd: &str,
    args: Vec<Value>,
) -> Result<Value, String> {
    let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
    match cmd {
        "bootstrap" => {
            let notified = hydrate_notify().notified();
            if !HYDRATED.load(Ordering::SeqCst) {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(30), notified).await;
            }
            let settings = store::get_public_settings();
            let default_workspace = default_workspace_from_settings(&settings);
            let bridge = probe_opencode_bridge(&default_workspace).await;
            let ollama = match cached_ollama() {
                Some(v) => v,
                None => detect_ollama().await,
            };
            Ok(json!({
                "settings": settings,
                "sessions": store::list_sessions(),
                "appVersion": env!("CARGO_PKG_VERSION"),
                "platform": platform_os(),
                "webview": webview_engine(),
                "opencode": provider_config::detect_opencode(),
                "bridge": bridge,
                "ollama": ollama,
                "defaultWorkspace": default_workspace,
                "dataDir": store::data_dir(),
            }))
        }
        "settings:update" => Ok(store::update_settings(&arg(0))),
        "settings:get" => Ok(store::get_public_settings()),
        "settings:saveProvider" => {
            let input = arg(0);
            if !input.is_object() {
                return Err("Некорректные данные провайдера.".into());
            }
            store::save_provider(&input)
        }
        "settings:deleteProvider" => Ok(store::delete_provider(arg(0).as_str().unwrap_or(""))),
        "settings:importOpencode" => Ok(import_opencode()),
        "settings:detectOllama" => {
            let (info, settings) = refresh_ollama().await;
            *OLLAMA_CACHE
                .get_or_init(|| std::sync::Mutex::new(Value::Null))
                .lock()
                .unwrap() = info.clone();
            if info["available"].as_bool() != Some(true) {
                return Err("Ollama не отвечает или не содержит моделей. Проверьте, что сервер запущен (ollama serve).".into());
            }
            Ok(settings)
        }
        "settings:fetchModels" => fetch_provider_models(&arg(0)).await,
        "settings:setActiveModel" => store::set_active_model(arg(0)),
        "settings:connectOpenCode" => {
            let activate = arg(0).as_bool().unwrap_or(true);
            let workspace = store::get_public_settings()["lastWorkspace"]
                .as_str()
                .unwrap_or("")
                .to_string();
            let workspace = if workspace.is_empty() {
                home_dir()
            } else {
                workspace
            };
            Ok(connect_opencode_bridge(activate, &workspace).await)
        }
        "settings:bridgeInfo" => {
            let workspace = store::get_public_settings()["lastWorkspace"]
                .as_str()
                .unwrap_or("")
                .to_string();
            let workspace = if workspace.is_empty() {
                home_dir()
            } else {
                workspace
            };
            Ok(probe_opencode_bridge(&workspace).await)
        }
        "settings:saveBridgeConfig" => store::save_bridge_config(&arg(0)),
        "settings:createSkill" => crate::skills::create_skill(&arg(0)),
        "settings:updateSkill" => crate::skills::update_skill(&arg(0)),
        "settings:deleteSkill" => crate::skills::delete_skill(arg(0).as_str().unwrap_or("")),
        "settings:toggleSkill" => crate::skills::toggle_skill(
            arg(0).as_str().unwrap_or(""),
            arg(1).as_bool().unwrap_or(false),
        ),
        "settings:installArchivedSkill" => {
            crate::skills::install_archived_skill(arg(0).as_str().unwrap_or(""))
        }
        "settings:refreshSkills" => Ok(store::get_public_settings()),
        "settings:openSkillDir" => {
            crate::skills::open_skill_dir(arg(0).as_str())?;
            Ok(Value::Null)
        }
        "settings:importSkillFolder" => {
            let picked = tauri::async_runtime::spawn_blocking(|| {
                rfd::FileDialog::new()
                    .set_title("????????????? ????? ?????? (? ?????? SKILL.md)")
                    .pick_folder()
            })
            .await
            .ok()
            .flatten();
            match picked {
                Some(p) => crate::skills::import_skill_folder(&p),
                None => Ok(
                    json!({ "settings": store::get_public_settings(), "imported": false, "message": "?????? ???????." }),
                ),
            }
        }
        "settings:addSkillDir" => {
            let picked = tauri::async_runtime::spawn_blocking(|| {
                rfd::FileDialog::new()
                    .set_title("???????? ????? ? ???????? (SKILL.md)")
                    .pick_folder()
            })
            .await
            .ok()
            .flatten();
            match picked {
                Some(p) => crate::skills::add_skill_dir(&p),
                None => Ok(
                    json!({ "settings": store::get_public_settings(), "added": false, "message": "????? ????? ???????." }),
                ),
            }
        }
        "settings:removeSkillDir" => Ok(crate::skills::remove_skill_dir(
            arg(0).as_str().unwrap_or(""),
        )),
        "settings:probeBridge" => Ok(crate::custom_bridge::probe_custom_bridge(&arg(0)).await),
        "settings:saveCustomBridge" => store::save_custom_bridge(&arg(0)),
        "settings:deleteCustomBridge" => {
            Ok(store::delete_custom_bridge(arg(0).as_str().unwrap_or("")))
        }
        "settings:toggleCustomBridge" => store::toggle_custom_bridge(
            arg(0).as_str().unwrap_or(""),
            arg(1).as_bool().unwrap_or(false),
        ),
        "settings:probeMcpServer" => {
            let input = arg(0);
            let transport = input
                .get("transport")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if transport != "stdio" && transport != "http" {
                return Err("Неизвестный транспорт MCP.".into());
            }
            let server = json!({
                "transport": transport,
                "command": input.get("command").and_then(|v| v.as_str()).unwrap_or("").trim(),
                "url": input.get("url").and_then(|v| v.as_str()).unwrap_or("").trim(),
            });
            Ok(probe_server_value(&server).await)
        }
        "settings:saveMcpServer" => {
            let res = store::save_mcp_server(&arg(0))?;
            invalidate_mcp_cache(None);
            Ok(res)
        }
        "settings:deleteMcpServer" => {
            let res = store::delete_mcp_server(arg(0).as_str().unwrap_or(""));
            invalidate_mcp_cache(None);
            Ok(res)
        }
        "settings:toggleMcpServer" => {
            let res = store::toggle_mcp_server(
                arg(0).as_str().unwrap_or(""),
                arg(1).as_bool().unwrap_or(false),
            )?;
            invalidate_mcp_cache(None);
            Ok(res)
        }
        "browser:open" => crate::browser::open_command(arg(0).as_str().unwrap_or("")).await,
        "browser:navigate" => crate::browser::navigate_command(arg(0).as_str().unwrap_or("")).await,
        "browser:setBounds" => crate::browser::set_bounds_command(&arg(0)),
        "browser:back" => crate::browser::back_command().await,
        "browser:forward" => crate::browser::forward_command().await,
        "browser:reload" => crate::browser::reload_command(),
        "browser:stop" => crate::browser::stop_command().await,
        "browser:state" => Ok(crate::browser::state_value()),
        "browser:close" => Ok(crate::browser::close_command()),
        "pty:create" => crate::pty_terminal::create_command(&arg(0)),
        "pty:write" => crate::pty_terminal::write_command(
            arg(0).as_str().unwrap_or(""),
            arg(1).as_str().unwrap_or(""),
        ),
        "pty:resize" => crate::pty_terminal::resize_command(
            arg(0).as_str().unwrap_or(""),
            arg(1).as_u64().unwrap_or(100),
            arg(2).as_u64().unwrap_or(30),
        ),
        "pty:kill" => Ok(crate::pty_terminal::kill_command(
            arg(0).as_str().unwrap_or(""),
        )),
        "workspace:choose" => {
            let picked = tauri::async_runtime::spawn_blocking(|| {
                rfd::FileDialog::new()
                    .set_title("Открыть папку проекта")
                    .pick_folder()
            })
            .await
            .ok()
            .flatten();
            match picked {
                Some(p) if valid_dir(&p.to_string_lossy()) => Ok(json!(p.to_string_lossy())),
                Some(_) => Err("Выбранная папка недоступна.".into()),
                None => Ok(Value::Null),
            }
        }
        "workspace:remember" => {
            let p = arg(0).as_str().unwrap_or("").trim().to_string();
            if p.is_empty() || !valid_dir(&p) {
                return Err("Папка не найдена.".into());
            }
            Ok(store::remember_workspace(
                &std::fs::canonicalize(&p)
                    .unwrap_or_else(|_| std::path::PathBuf::from(&p))
                    .to_string_lossy(),
            ))
        }
        "sessions:get" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            let active = agent::is_session_running(&id);
            Ok(store::load_session(&id, active).unwrap_or(Value::Null))
        }
        "sessions:list" => Ok(Value::Array(store::list_sessions())),
        "sessions:delete" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            if agent::is_session_running(&id) {
                // Stop the active run and wait for it to finish so it cannot
                // re-create the session file after deletion.
                agent::abort_session(&id);
                for _ in 0..80 {
                    if !agent::is_session_running(&id) {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                if agent::is_session_running(&id) {
                    return Err(
                        "Theta ещё отвечает в этой сессии. Остановите ответ и повторите.".into(),
                    );
                }
            }
            store::delete_session(&id);
            crate::emit(json!({ "type": "session:deleted", "id": id }));
            Ok(json!(true))
        }
        "sessions:rename" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            if agent::is_session_running(&id) {
                return Err("Нельзя переименовать сессию, пока Theta отвечает.".into());
            }
            let title_value = arg(1);
            let title = title_value.as_str().unwrap_or("");
            store::rename_session(&id, title)?;
            let clean = title.split_whitespace().collect::<Vec<_>>().join(" ");
            let clean = if clean.is_empty() {
                "Новая сессия".to_string()
            } else {
                clean.chars().take(80).collect::<String>()
            };
            crate::emit(json!({ "type": "session:meta", "sessionId": id, "title": clean }));
            Ok(Value::Null)
        }
        "sessions:clearAll" => {
            if agent::has_active_runs() {
                return Err("Сначала остановите активные ответы Theta.".into());
            }
            let ids: Vec<String> = store::list_sessions()
                .iter()
                .filter_map(|s| s["id"].as_str().map(|x| x.to_string()))
                .collect();
            store::delete_all_sessions();
            for id in ids {
                crate::emit(json!({ "type": "session:deleted", "id": id }));
            }
            Ok(json!(true))
        }
        "sessions:exportData" => {
            let id = arg(0).as_str().map(|s| s.to_string());
            let (text, _, _) = build_chats_export(id.as_deref())?;
            Ok(json!(text))
        }
        "sessions:importData" => run_chat_import(arg(0).as_str().unwrap_or("")),
        "sessions:exportDialog" => {
            let id = arg(0).as_str().map(|s| s.to_string());
            Ok(export_dialog(id).await)
        }
        "sessions:importDialog" => import_dialog().await,
        "agent:send" => {
            let input = arg(0);
            if !input.is_object() {
                return Ok(json!({ "ok": false, "error": "Некорректный запрос." }));
            }
            Ok(agent::send_to_session(&input))
        }
        "agent:edit" => {
            let input = arg(0);
            if !input.is_object() {
                return Ok(json!({ "ok": false, "error": "Некорректный запрос." }));
            }
            Ok(agent::edit_message_and_resend(&input))
        }
        "agent:abort" => {
            agent::abort_session(arg(0).as_str().unwrap_or(""));
            Ok(Value::Null)
        }
        "agent:approve" => {
            let input = arg(0);
            agent::approve_tool(
                input
                    .get("sessionId")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
                input
                    .get("toolMessageId")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
                input
                    .get("decision")
                    .and_then(|v| v.as_str())
                    .unwrap_or("once"),
            );
            Ok(Value::Null)
        }
        "changes:revert" => {
            revert_change(arg(0).as_str().unwrap_or(""), arg(1).as_str().unwrap_or(""))
        }
        "files:tree" => Ok(json!(tools::list_tree(
            arg(0).as_str().unwrap_or(""),
            arg(1).as_str().unwrap_or("")
        )?)),
        "files:read" => {
            tools::read_workspace_file(arg(0).as_str().unwrap_or(""), arg(1).as_str().unwrap_or(""))
        }
        "files:write" => tools::write_workspace_file(
            arg(0).as_str().unwrap_or(""),
            arg(1).as_str().unwrap_or(""),
            arg(2).as_str().unwrap_or(""),
        ),
        "files:find" => Ok(json!(tools::find_workspace_files(
            arg(0).as_str().unwrap_or(""),
            arg(1).as_str().unwrap_or("")
        )?)),
        "terminal:run" => Ok(terminal::terminal_run(&arg(0))),
        "terminal:stop" => {
            terminal::terminal_stop(arg(0).as_str().unwrap_or(""));
            Ok(Value::Null)
        }
        "net:check" => Ok(netcheck::check_network().await),
        "app:info" => Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "electron": "Rust / Tauri",
            "chrome": webview_engine(),
            "node": "—",
            "platform": platform_os(),
            "webview": webview_engine(),
            "arch": "x64",
            "dataDir": store::data_dir(),
        })),
        "app:openDataDir" => {
            let dir = store::data_dir();
            let _ = std::fs::create_dir_all(&dir);
            open_path(&dir)?;
            Ok(Value::Null)
        }
        "app:enablePortableData" => enable_portable_data(),
        "app:restart" => {
            if let Some(app) = crate::APP.get() {
                let handle = app.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    handle.restart();
                });
                Ok(Value::Null)
            } else {
                Err("Приложение ещё не готово.".into())
            }
        }
        "app:isMaximized" => Ok(json!(window.is_maximized().unwrap_or(false))),
        "app:minimize" => {
            let _ = window.minimize();
            Ok(Value::Null)
        }
        "app:toggleMaximize" => {
            if window.is_maximized().unwrap_or(false) {
                let _ = window.unmaximize();
            } else {
                let _ = window.maximize();
            }
            Ok(Value::Null)
        }
        "app:close" => {
            let _ = window.close();
            Ok(Value::Null)
        }
        "window:drag" => {
            let _ = window.start_dragging();
            Ok(Value::Null)
        }
        _ => Err(format!("Неизвестная команда: {cmd}")),
    }
}
