#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod api;
mod browser;
mod chat_transfer;
mod custom_bridge;
mod llm;
mod mcp;
mod netcheck;
mod opencode_bridge;
mod provider_config;
mod pty_terminal;
mod skills;
mod store;
mod terminal;
mod tools;
mod util;

use serde_json::Value;
use std::sync::OnceLock;
use tauri::{Emitter, Manager, WindowEvent};

pub static APP: OnceLock<tauri::AppHandle> = OnceLock::new();

/// Emit a Theta renderer event to all windows.
pub fn emit(event: Value) {
    if let Some(app) = APP.get() {
        let _ = app.emit("theta:event", event);
    }
}

#[tauri::command]
async fn api(window: tauri::Window, cmd: String, args: Vec<Value>) -> Result<Value, String> {
    api::handle_api(window, &cmd, args).await
}

#[tauri::command]
fn window_drag(window: tauri::Window) {
    let _ = window.start_dragging();
}

fn main() {
    let data_dir = util::app_data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    store::init_store(&data_dir);
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![api, window_drag])
        .setup(|app| {
            let _ = APP.set(app.handle().clone());
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_title("Theta");
            }
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let (ollama, _) = provider_config::auto_hydrate_providers().await;
                api::mark_hydrated(ollama);
                let _ = handle;
            });
            Ok(())
        })
        .on_window_event(|_window, event| {
            if let WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed = event {
                agent::abort_all_runs();
                terminal::stop_all_terminals();
                pty_terminal::stop_all_pty();
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running Theta");
}
