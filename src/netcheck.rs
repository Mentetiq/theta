use crate::opencode_bridge::probe_opencode_bridge;
use crate::provider_config::ollama_base_url;
use crate::store;
use futures_util::future::join_all;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub async fn check_network() -> Value {
    let ollama = format!("{}/models", ollama_base_url().trim_end_matches('/'));
    let endpoints: Vec<(&str, &str, String, &str, u64)> = vec![
        (
            "web",
            "Веб (example.com)",
            "https://example.com/".into(),
            "network",
            10_000,
        ),
        (
            "openai",
            "OpenAI API",
            "https://api.openai.com/v1/models".into(),
            "network",
            10_000,
        ),
        (
            "anthropic",
            "Anthropic API",
            "https://api.anthropic.com/v1/models".into(),
            "network",
            10_000,
        ),
        (
            "google",
            "Google Gemini API",
            "https://generativelanguage.googleapis.com/v1beta/models".into(),
            "network",
            10_000,
        ),
        (
            "openrouter",
            "OpenRouter API",
            "https://openrouter.ai/api/v1/models".into(),
            "network",
            10_000,
        ),
        (
            "deepseek",
            "DeepSeek API",
            "https://api.deepseek.com/models".into(),
            "network",
            10_000,
        ),
        ("ollama", "Ollama (локально)", ollama, "local", 4000),
    ];
    let workspace = {
        let s = store::get_public_settings();
        s["lastWorkspace"]
            .as_str()
            .filter(|w| !w.is_empty())
            .unwrap_or("")
            .to_string()
    };
    let probes = endpoints.into_iter().map(|(id, label, url, group, timeout_ms)| async move {
        let started = Instant::now();
        let client = reqwest::Client::builder().timeout(Duration::from_millis(timeout_ms)).build();
        match client {
            Ok(c) => match c.get(&url).header("Accept", "*/*").header("User-Agent", "Mozilla/5.0 Theta/3.4").send().await {
                Ok(res) => {
                    let status = res.status().as_u16();
                    let _ = res.bytes().await;
                    json!({ "id": id, "label": label, "url": url, "group": group, "ok": true, "status": status, "latencyMs": started.elapsed().as_millis() as i64 })
                }
                Err(e) => json!({ "id": id, "label": label, "url": url, "group": group, "ok": false, "latencyMs": started.elapsed().as_millis() as i64, "error": format!("{e}") }),
            },
            Err(e) => json!({ "id": id, "label": label, "url": url, "group": group, "ok": false, "latencyMs": 0, "error": format!("{e}") }),
        }
    });
    let (results, bridge_probe) = tokio::join!(join_all(probes), probe_opencode_bridge(&workspace));
    let mut items: Vec<Value> = results;
    let bridge_started = Instant::now();
    if bridge_probe["available"].as_bool() == Some(true) {
        items.push(json!({
            "id": "opencode",
            "label": "OpenCode (локальный сервис)",
            "url": bridge_probe["url"].as_str().unwrap_or("http://127.0.0.1"),
            "group": "bridge",
            "ok": true,
            "status": 200,
            "latencyMs": bridge_started.elapsed().as_millis() as i64,
        }));
    } else {
        items.push(json!({
            "id": "opencode",
            "label": "OpenCode (локальный сервис)",
            "url": "http://127.0.0.1",
            "group": "bridge",
            "ok": false,
            "latencyMs": bridge_started.elapsed().as_millis() as i64,
            "error": bridge_probe["error"].as_str().unwrap_or("Локальный сервис OpenCode не найден."),
        }));
    }
    json!({ "checkedAt": crate::util::now_ms(), "items": items })
}
