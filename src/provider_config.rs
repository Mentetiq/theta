use crate::opencode_bridge::{connect_opencode_bridge, fetch_opencode_models};
use crate::store;
use crate::util::{home_dir, now_ms};
use serde_json::{json, Value};
use std::fs;
use std::time::Duration;

// ---------------------------------------------------------------------------
// OpenCode config parsing

pub fn find_opencode_config() -> Option<String> {
    let home = home_dir();
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(p) = std::env::var("OPENCODE_CONFIG") {
        if !p.trim().is_empty() {
            candidates.push(p);
        }
    }
    for rel in [
        ".config/opencode/opencode.json",
        ".config/opencode/opencode.jsonc",
        ".config/opencode/config.json",
    ] {
        candidates.push(format!("{}/{}", home.replace('\\', "/"), rel));
    }
    candidates
        .into_iter()
        .find(|p| std::path::Path::new(p).is_file())
}

fn strip_json_comments(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::new();
    let mut in_string = false;
    let mut escaped = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            out.push('\n');
            continue;
        }
        if ch == '/' && next == Some('*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    // Remove trailing commas before } or ] outside strings.
    let mut result = String::new();
    let mut in_str = false;
    let mut esc = false;
    let chs: Vec<char> = out.chars().collect();
    for idx in 0..chs.len() {
        let c = chs[idx];
        if in_str {
            result.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        if c == '"' {
            in_str = true;
            result.push(c);
            continue;
        }
        if c == ',' {
            let mut j = idx + 1;
            while j < chs.len() && chs[j].is_whitespace() {
                j += 1;
            }
            if j < chs.len() && (chs[j] == '}' || chs[j] == ']') {
                continue;
            }
        }
        result.push(c);
    }
    result
}

fn resolve_env_placeholder(value: Option<&Value>) -> Option<String> {
    let v = value?.as_str()?.trim();
    if v.starts_with("{env:") && v.ends_with('}') {
        let name = &v[5..v.len() - 1];
        return std::env::var(name).ok().filter(|s| !s.is_empty());
    }
    if v.is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

fn is_local_url(url: &str) -> bool {
    if let Ok(u) = reqwest::Url::parse(url) {
        if let Some(host) = u.host_str() {
            let h = host.to_lowercase();
            return h == "localhost"
                || h == "127.0.0.1"
                || h == "0.0.0.0"
                || h == "::1"
                || h.ends_with(".local");
        }
    }
    false
}

fn infer_kind(provider_id: &str, cfg: &Value) -> &'static str {
    let probes = format!(
        "{} {} {} {} {}",
        cfg.get("npm").and_then(|v| v.as_str()).unwrap_or(""),
        cfg.get("api").and_then(|v| v.as_str()).unwrap_or(""),
        provider_id,
        cfg.get("options")
            .and_then(|o| o.get("baseURL"))
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        cfg.get("settings")
            .and_then(|s| s.get("baseURL"))
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    )
    .to_lowercase();
    if probes.contains("anthropic") || probes.contains("claude") {
        "anthropic"
    } else if probes.contains("google")
        || probes.contains("gemini")
        || probes.contains("generativelanguage")
    {
        "google"
    } else {
        "openai"
    }
}

fn pretty_provider_name(id: &str) -> String {
    let known = [
        ("openai", "OpenAI"),
        ("anthropic", "Anthropic"),
        ("google", "Google Gemini"),
        ("gemini", "Google Gemini"),
        ("openrouter", "OpenRouter"),
        ("deepseek", "DeepSeek"),
        ("groq", "Groq"),
        ("xai", "xAI"),
        ("mistral", "Mistral"),
        ("ollama", "Ollama"),
        ("lmstudio", "LM Studio"),
    ];
    let lower = id.to_lowercase();
    for (k, v) in known {
        if lower == k {
            return v.to_string();
        }
    }
    id.split(['-', '_', ' '])
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut chars = p.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub struct ParsedProvider {
    pub provider_id: String,
    pub name: String,
    pub kind: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub models: Vec<Value>,
}

pub struct ParsedConfig {
    pub config_path: Option<String>,
    pub providers: Vec<ParsedProvider>,
    pub warnings: Vec<String>,
}

pub fn parse_opencode_config() -> ParsedConfig {
    let config_path = find_opencode_config();
    let mut warnings = Vec::new();
    let mut providers = Vec::new();
    let Some(path) = &config_path else {
        return ParsedConfig {
            config_path: None,
            providers,
            warnings,
        };
    };
    let raw = match fs::read_to_string(path) {
        Ok(t) => t.trim_start_matches('\u{feff}').to_string(),
        Err(_) => {
            warnings.push("Не удалось прочитать файл конфигурации OpenCode.".into());
            return ParsedConfig {
                config_path,
                providers,
                warnings,
            };
        }
    };
    let parsed: Value = match serde_json::from_str(&strip_json_comments(&raw)) {
        Ok(v) => v,
        Err(_) => {
            warnings.push("Не удалось разобрать файл конфигурации OpenCode.".into());
            return ParsedConfig {
                config_path,
                providers,
                warnings,
            };
        }
    };
    let Some(container) = parsed
        .get("providers")
        .or_else(|| parsed.get("provider"))
        .and_then(|v| v.as_object())
    else {
        return ParsedConfig {
            config_path,
            providers,
            warnings,
        };
    };
    for (provider_id, raw_cfg) in container {
        let Some(cfg) = raw_cfg.as_object() else {
            continue;
        };
        let cfg_val = Value::Object(cfg.clone());
        let kind = infer_kind(provider_id, &cfg_val);
        let settings = cfg.get("settings").and_then(|v| v.as_object());
        let options = cfg.get("options").and_then(|v| v.as_object());
        let base_raw = settings
            .and_then(|s| s.get("baseURL"))
            .or_else(|| options.and_then(|o| o.get("baseURL")))
            .or_else(|| cfg.get("baseUrl"))
            .or_else(|| cfg.get("baseURL"))
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| store::default_base_url(kind).leak());
        let mut base_url = base_raw.trim().to_string();
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            base_url = format!("https://{base_url}");
        }
        let base_url = base_url.trim_end_matches('/').to_string();
        let raw_key = settings
            .and_then(|s| s.get("apiKey"))
            .or_else(|| options.and_then(|o| o.get("apiKey")))
            .or_else(|| cfg.get("apiKey"));
        let api_key = resolve_env_placeholder(raw_key);
        let Some(raw_models) = cfg.get("models").and_then(|v| v.as_object()) else {
            warnings.push(format!(
                "{}: в конфиге нет моделей — провайдер пропущен.",
                pretty_provider_name(provider_id)
            ));
            continue;
        };
        let mut models: Vec<Value> = Vec::new();
        for (model_id, raw_model) in raw_models {
            if model_id.is_empty() {
                continue;
            }
            let m = raw_model.as_object().cloned().unwrap_or_default();
            let limit = m.get("limit").and_then(|v| v.as_object());
            let caps = m.get("capabilities").and_then(|v| v.as_object());
            let mut model = json!({ "id": model_id });
            if let Some(name) = m
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                model["name"] = json!(name);
            }
            let context = limit
                .and_then(|l| l.get("context").or_else(|| l.get("input")))
                .and_then(|v| v.as_f64())
                .or_else(|| m.get("context_length").and_then(|v| v.as_f64()))
                .or_else(|| m.get("contextLength").and_then(|v| v.as_f64()));
            if let Some(c) = context.filter(|c| *c > 0.0) {
                model["contextLimit"] = json!(c.round() as i64);
            }
            let output = limit
                .and_then(|l| l.get("output").or_else(|| l.get("outputTokens")))
                .and_then(|v| v.as_f64())
                .or_else(|| m.get("maxTokens").and_then(|v| v.as_f64()));
            if let Some(o) = output.filter(|o| *o > 0.0) {
                model["outputLimit"] = json!(o.round() as i64);
            }
            let reasoning = m
                .get("reasoning")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                || caps
                    .and_then(|c| c.get("reasoning"))
                    .map(|r| {
                        r.as_bool().unwrap_or(false)
                            || r.get("supported")
                                .and_then(|s| s.as_bool())
                                .unwrap_or(false)
                    })
                    .unwrap_or(false);
            if reasoning {
                model["reasoning"] = json!(true);
            }
            models.push(model);
        }
        if models.is_empty() {
            continue;
        }
        if api_key.is_none() && !is_local_url(&base_url) {
            warnings.push(format!(
                "{}: не найден API-ключ — провайдер пропущен.",
                pretty_provider_name(provider_id)
            ));
            continue;
        }
        providers.push(ParsedProvider {
            provider_id: provider_id.clone(),
            name: pretty_provider_name(provider_id),
            kind: kind.to_string(),
            base_url,
            api_key,
            models,
        });
    }
    ParsedConfig {
        config_path,
        providers,
        warnings,
    }
}

pub fn detect_opencode() -> Value {
    let parsed = parse_opencode_config();
    json!({
        "available": !parsed.providers.is_empty(),
        "configPath": parsed.config_path,
        "providerCount": parsed.providers.len(),
    })
}

#[allow(clippy::too_many_arguments)]
fn upsert_imported_provider(
    source: &str,
    key: &str,
    preferred_id: &str,
    name: &str,
    kind: &str,
    base_url: &str,
    transport: Option<&str>,
    api_key: Option<&str>,
    models: Vec<Value>,
) -> Result<(), String> {
    let current = store::get_public_settings();
    let providers = current["providers"].as_array().cloned().unwrap_or_default();
    let existing = providers.iter().find(|p| {
        let src = p["source"].as_str().unwrap_or("");
        src == source && (p["id"] == key || p["name"] == name || p["id"] == preferred_id)
    });
    let id = existing
        .and_then(|p| p["id"].as_str())
        .unwrap_or(preferred_id)
        .to_string();
    let mut input = json!({
        "id": id,
        "name": name,
        "kind": kind,
        "baseUrl": base_url,
        "models": models,
        "source": source,
    });
    if let Some(t) = transport {
        input["transport"] = json!(t);
    }
    if let Some(k) = api_key {
        if !k.is_empty() {
            input["apiKey"] = json!(k);
        }
    }
    store::save_provider(&input).map(|_| ())
}

pub fn import_opencode_internal() -> (usize, Vec<String>, String) {
    let mut parsed = parse_opencode_config();
    if parsed.config_path.is_none() {
        return (0, vec![], "Конфигурация OpenCode не найдена.".into());
    }
    let mut imported = 0;
    for p in &parsed.providers {
        let source = "opencode";
        let key = format!("opencode-{}", p.provider_id);
        let preferred = key.clone();
        match upsert_imported_provider(
            source,
            &key,
            &preferred,
            &p.name,
            &p.kind,
            &p.base_url,
            Some("auto"),
            p.api_key.as_deref(),
            p.models.clone(),
        ) {
            Ok(_) => imported += 1,
            Err(e) => parsed.warnings.push(format!("{}: {}", p.name, e)),
        }
    }
    if imported > 0 {
        store::set_imported_opencode_at(now_ms());
    }
    let message = if imported > 0 {
        format!("Импортировано провайдеров из OpenCode: {}.", imported)
    } else {
        parsed.warnings.first().cloned().unwrap_or_else(|| {
            "В конфигурации OpenCode не нашлось провайдеров с моделями и ключами.".into()
        })
    };
    (imported, parsed.warnings, message)
}

pub fn import_opencode() -> Value {
    let (imported, warnings, message) = import_opencode_internal();
    json!({
        "settings": store::get_public_settings(),
        "imported": imported,
        "warnings": warnings,
        "message": message,
    })
}

// ---------------------------------------------------------------------------
// Ollama

pub fn ollama_base_url() -> String {
    let raw = std::env::var("OLLAMA_HOST")
        .unwrap_or_default()
        .trim()
        .to_string();
    if raw.is_empty() {
        return "http://127.0.0.1:11434/v1".into();
    }
    let mut url = raw;
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        url = format!("http://{url}");
    }
    let mut url = url.trim_end_matches('/').to_string();
    if !url.to_lowercase().ends_with("/v1") {
        url.push_str("/v1");
    }
    url
}

pub async fn detect_ollama() -> Value {
    let base_url = ollama_base_url();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(1800))
        .build()
        .unwrap_or_default();
    match client.get(format!("{base_url}/models")).send().await {
        Ok(res) if res.status().is_success() => {
            let json: Value = res.json().await.unwrap_or(Value::Null);
            let mut models: Vec<String> = json
                .get("data")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| {
                            m.get("id")
                                .and_then(|v| v.as_str())
                                .map(|s| s.trim().to_string())
                        })
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            models.sort();
            models.dedup();
            json!({ "available": !models.is_empty(), "baseUrl": base_url, "models": models })
        }
        _ => json!({ "available": false, "baseUrl": base_url, "models": [] }),
    }
}

pub fn add_ollama_provider(info: &Value) -> bool {
    let available = info["available"].as_bool().unwrap_or(false);
    let models: Vec<Value> = info["models"]
        .as_array()
        .map(|arr| arr.iter().map(|id| json!({ "id": id.as_str().unwrap_or(""), "contextLimit": 32768, "outputLimit": 8192 })).collect())
        .unwrap_or_default();
    if !available || models.is_empty() {
        return false;
    }
    let base_url = info["baseUrl"]
        .as_str()
        .unwrap_or("http://127.0.0.1:11434/v1");
    upsert_imported_provider(
        "ollama",
        "ollama",
        "ollama",
        "Ollama (локально)",
        "openai",
        base_url,
        Some("chat"),
        None,
        models,
    )
    .is_ok()
}

pub async fn refresh_ollama() -> (Value, Value) {
    let info = detect_ollama().await;
    if info["available"].as_bool() == Some(true) {
        add_ollama_provider(&info);
    }
    (info, store::get_public_settings())
}

pub async fn auto_hydrate_providers() -> (Value, Value) {
    let info = detect_ollama().await;
    if !store::is_first_run() {
        return (info, store::get_public_settings());
    }
    if std::env::var("THETA_NO_AUTOIMPORT").unwrap_or_default() == "1" {
        return (info, store::get_public_settings());
    }
    let initial = store::get_public_settings();
    if initial["providers"]
        .as_array()
        .map(|a| !a.is_empty())
        .unwrap_or(false)
    {
        return (info, initial);
    }
    let mut bridge_connected = false;
    if initial["bridgeAutoConnect"].as_bool().unwrap_or(true) {
        let workspace = initial["lastWorkspace"].as_str().unwrap_or("");
        let res = connect_opencode_bridge(false, workspace).await;
        bridge_connected = res["connected"].as_bool() == Some(true);
    }
    let (oc_imported, _, _) = import_opencode_internal();
    let ollama_added = if info["available"].as_bool() == Some(true) {
        // replace info with added flag if needed
        add_ollama_provider(&info)
    } else {
        false
    };
    let settings = store::get_public_settings();
    if settings["activeModel"].is_null() {
        if bridge_connected {
            let providers = store::get_public_settings()["providers"].clone();
            if let Some(bp) = providers
                .as_array()
                .and_then(|arr| arr.iter().find(|p| p["id"] == "opencode"))
            {
                if let Some(model) = bp["models"]
                    .as_array()
                    .and_then(|m| m.first())
                    .and_then(|m| m["id"].as_str())
                {
                    let _ = store::set_active_model(
                        json!({ "providerId": "opencode", "modelId": model }),
                    );
                }
            }
        } else if ollama_added {
            if let Some(op) = store::get_runtime_provider("ollama") {
                if let Some(model) = op["models"]
                    .as_array()
                    .and_then(|m| m.first())
                    .and_then(|m| m["id"].as_str())
                {
                    let _ = store::set_active_model(
                        json!({ "providerId": "ollama", "modelId": model }),
                    );
                }
            }
        }
    }
    eprintln!(
        "[theta] hydrated providers: opencode-bridge={} opencode-config={} ollama={}",
        bridge_connected, oc_imported, ollama_added
    );
    (info, store::get_public_settings())
}

// ---------------------------------------------------------------------------
// Fetch models from providers

pub fn extract_api_error(status: u16, body: &str, secret: &str) -> String {
    let mut detail = String::new();
    if let Ok(json) = serde_json::from_str::<Value>(body) {
        let err = json.get("error");
        if let Some(s) = err.and_then(|e| e.as_str()) {
            detail = s.to_string();
        } else if let Some(obj) = err.and_then(|e| e.as_object()) {
            detail = obj
                .get("message")
                .or_else(|| obj.get("msg"))
                .or_else(|| obj.get("code"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
        } else if let Some(m) = json.get("message").and_then(|v| v.as_str()) {
            detail = m.to_string();
        }
    } else if !body.trim().is_empty() {
        detail = body.trim().chars().take(300).collect();
    }
    let detail = crate::util::redact_secrets(&detail, &[secret]);
    let hint = match status {
        401 => " Похоже, API-ключ неверный или истёк — проверьте его в настройках провайдера.",
        402 => " На балансе провайдера недостаточно средств.",
        403 => " Доступ запрещён: ключ не имеет прав на этот ресурс или провайдер ограничивает клиентов.",
        404 => " Проверьте Base URL и идентификатор модели.",
        429 => " Слишком много запросов или закончилась квота — попробуйте позже.",
        500..=599 => " Ошибка на стороне провайдера — попробуйте ещё раз чуть позже.",
        _ => "",
    };
    let d = if detail.is_empty() {
        String::new()
    } else {
        format!(" {detail}")
    };
    format!("Запрос отклонён (HTTP {status}).{d}{hint}")
}

fn pick_number(vals: &[Option<&Value>]) -> Option<i64> {
    for v in vals.iter().flatten() {
        if let Some(n) = v.as_f64() {
            if n > 0.0 {
                return Some(n.round() as i64);
            }
        }
    }
    None
}

fn http_client(timeout_secs: u64) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .unwrap_or_default()
}

async fn fetch_openai_models(base_url: &str, api_key: &str) -> Result<Vec<Value>, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let trimmed = trimmed
        .trim_end_matches("/chat/completions")
        .trim_end_matches("/responses")
        .trim_end_matches("/models")
        .trim_end_matches('/');
    let url = format!("{trimmed}/models");
    let client = http_client(25);
    let mut req = client.get(&url).header("Accept", "application/json");
    if !api_key.is_empty() {
        req = req.bearer_auth(api_key);
    }
    let res = req
        .send()
        .await
        .map_err(|e| format!("Не удалось подключиться: {e}"))?;
    let status = res.status().as_u16();
    let text = res.text().await.unwrap_or_default();
    if status >= 400 {
        return Err(extract_api_error(status, &text, api_key));
    }
    let json: Value =
        serde_json::from_str(&text).map_err(|_| "Сервер вернул некорректный JSON.".to_string())?;
    let list = json
        .get("data")
        .and_then(|v| v.as_array())
        .or_else(|| json.get("models").and_then(|v| v.as_array()))
        .cloned()
        .unwrap_or_default();
    let mut models: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in list {
        let id = item
            .get("id")
            .or_else(|| item.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        let mut model = json!({ "id": id });
        if let Some(name) = item
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && *s != id)
        {
            model["name"] = json!(name);
        }
        let context = pick_number(&[
            item.get("context_length"),
            item.get("max_context_length"),
            item.get("top_provider")
                .and_then(|t| t.get("context_length")),
            item.get("limit").and_then(|l| l.get("context")),
        ]);
        if let Some(c) = context {
            model["contextLimit"] = json!(c);
        }
        let output = pick_number(&[
            item.get("top_provider")
                .and_then(|t| t.get("max_completion_tokens")),
            item.get("max_output_tokens"),
            item.get("max_completion_tokens"),
            item.get("limit").and_then(|l| l.get("output")),
        ]);
        if let Some(o) = output {
            model["outputLimit"] = json!(o);
        }
        let reasoning = item
            .get("reasoning")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || item
                .get("supported_parameters")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter().any(|p| {
                        matches!(
                            p.as_str(),
                            Some("reasoning")
                                | Some("include_reasoning")
                                | Some("reasoning_effort")
                        )
                    })
                })
                .unwrap_or(false);
        if reasoning {
            model["reasoning"] = json!(true);
        }
        models.push(model);
    }
    models.sort_by(|a, b| {
        a["id"]
            .as_str()
            .unwrap_or("")
            .cmp(b["id"].as_str().unwrap_or(""))
    });
    models.truncate(3000);
    Ok(models)
}

async fn fetch_anthropic_models(base_url: &str, api_key: &str) -> Result<Vec<Value>, String> {
    let mut base = base_url.trim().trim_end_matches('/').to_string();
    if base.to_lowercase().ends_with("/v1/models") {
        base.truncate(base.len() - "/v1/models".len());
    } else if base.to_lowercase().ends_with("/v1") {
        base.truncate(base.len() - 3);
    }
    let client = http_client(25);
    let mut models: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut after_id = String::new();
    for _ in 0..6 {
        let url = if after_id.is_empty() {
            format!("{base}/v1/models?limit=1000")
        } else {
            format!("{base}/v1/models?limit=1000&after_id={after_id}")
        };
        let mut req = client
            .get(&url)
            .header("Accept", "application/json")
            .header("anthropic-version", "2023-06-01");
        if !api_key.is_empty() {
            req = req.header("x-api-key", api_key);
        }
        let res = req
            .send()
            .await
            .map_err(|e| format!("Не удалось подключиться: {e}"))?;
        let status = res.status().as_u16();
        let text = res.text().await.unwrap_or_default();
        if status >= 400 {
            return Err(extract_api_error(status, &text, api_key));
        }
        let json: Value = serde_json::from_str(&text)
            .map_err(|_| "Сервер вернул некорректный JSON.".to_string())?;
        if let Some(arr) = json.get("data").and_then(|v| v.as_array()) {
            for item in arr {
                let id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if id.is_empty() || !seen.insert(id.clone()) {
                    continue;
                }
                let mut model = json!({ "id": id, "contextLimit": 200000, "outputLimit": 32000, "reasoning": true });
                if let Some(display) = item
                    .get("display_name")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty() && *s != id)
                {
                    model["name"] = json!(display);
                }
                models.push(model);
            }
        }
        if json.get("has_more").and_then(|v| v.as_bool()) != Some(true) {
            break;
        }
        after_id = json
            .get("last_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if after_id.is_empty() {
            break;
        }
    }
    Ok(models)
}

async fn fetch_google_models(base_url: &str, api_key: &str) -> Result<Vec<Value>, String> {
    if api_key.is_empty() {
        return Err("Для Google Gemini нужен API-ключ.".into());
    }
    let mut base = base_url.trim().trim_end_matches('/').to_string();
    for suffix in ["/v1beta/models", "/v1/models", "/v1beta", "/v1"] {
        if base.to_lowercase().ends_with(suffix) {
            base.truncate(base.len() - suffix.len());
            break;
        }
    }
    let client = http_client(25);
    let mut models: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut page_token = String::new();
    for _ in 0..6 {
        let url = if page_token.is_empty() {
            format!("{base}/v1beta/models?pageSize=1000")
        } else {
            format!("{base}/v1beta/models?pageSize=1000&pageToken={page_token}")
        };
        let res = client
            .get(&url)
            .header("Accept", "application/json")
            .header("x-goog-api-key", api_key)
            .send()
            .await
            .map_err(|e| format!("Не удалось подключиться: {e}"))?;
        let status = res.status().as_u16();
        let text = res.text().await.unwrap_or_default();
        if status >= 400 {
            return Err(extract_api_error(status, &text, api_key));
        }
        let json: Value = serde_json::from_str(&text)
            .map_err(|_| "Сервер вернул некорректный JSON.".to_string())?;
        if let Some(arr) = json.get("models").and_then(|v| v.as_array()) {
            for item in arr {
                let raw_name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let id = raw_name
                    .strip_prefix("models/")
                    .unwrap_or(raw_name)
                    .trim()
                    .to_string();
                if id.is_empty() || !seen.insert(id.clone()) {
                    continue;
                }
                if let Some(methods) = item
                    .get("supportedGenerationMethods")
                    .and_then(|v| v.as_array())
                {
                    if !methods.is_empty()
                        && !methods
                            .iter()
                            .any(|m| m.as_str() == Some("generateContent"))
                    {
                        continue;
                    }
                }
                let mut model = json!({ "id": id });
                if let Some(display) = item
                    .get("displayName")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty() && *s != id)
                {
                    model["name"] = json!(display);
                }
                if let Some(c) = pick_number(&[item.get("inputTokenLimit")]) {
                    model["contextLimit"] = json!(c);
                }
                if let Some(o) = pick_number(&[item.get("outputTokenLimit")]) {
                    model["outputLimit"] = json!(o);
                }
                let lower = id.to_lowercase();
                if lower.contains("thinking")
                    || lower.contains("gemini-2.5")
                    || lower.contains("gemini-3")
                {
                    model["reasoning"] = json!(true);
                }
                models.push(model);
            }
        }
        page_token = json
            .get("nextPageToken")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if page_token.is_empty() {
            break;
        }
    }
    Ok(models)
}

pub async fn fetch_provider_models(input: &Value) -> Result<Value, String> {
    let kind = input
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("openai");
    if kind == "opencode" {
        let (bridge, models) = fetch_opencode_models("").await;
        if bridge["available"].as_bool() != Some(true) || models.is_empty() {
            return Err(bridge["error"]
                .as_str()
                .unwrap_or("OpenCode не найден или не содержит доступных моделей.")
                .to_string());
        }
        return Ok(json!({ "models": models }));
    }
    let stored_provider = input
        .get("providerId")
        .and_then(|v| v.as_str())
        .and_then(store::get_runtime_provider);
    let mut base_url = input
        .get("baseUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if base_url.is_empty() {
        if let Some(stored) = &stored_provider {
            if let Some(u) = stored["baseUrl"].as_str().filter(|s| !s.trim().is_empty()) {
                base_url = u.trim().to_string();
            }
        }
    }
    if base_url.is_empty() {
        base_url = store::default_base_url(kind);
    }
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        base_url = format!("https://{base_url}");
    }
    if reqwest::Url::parse(&base_url).is_err() {
        return Err(
            "Укажите корректный Base URL или оставьте поле пустым — подставится стандартный адрес."
                .into(),
        );
    }
    crate::util::validate_api_base_url(&base_url)?;
    let mut api_key = input
        .get("apiKey")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if api_key.is_empty() {
        if let Some(rt) = &stored_provider {
            let stored_key = rt.get("apiKey").and_then(|v| v.as_str()).unwrap_or("");
            if !stored_key.is_empty() {
                let stored_base = rt.get("baseUrl").and_then(|v| v.as_str()).unwrap_or("");
                if !stored_base.is_empty() && !crate::util::same_origin(&base_url, stored_base) {
                    return Err("Base URL указывает на другой адрес. Введите API-ключ заново, чтобы не отправлять сохранённый ключ на новый адрес.".into());
                }
                api_key = stored_key.to_string();
            }
        }
    }
    let models = match kind {
        "openai" => fetch_openai_models(&base_url, &api_key).await?,
        "anthropic" => fetch_anthropic_models(&base_url, &api_key).await?,
        "google" => fetch_google_models(&base_url, &api_key).await?,
        _ => return Err("Неизвестный тип API.".into()),
    };
    if models.is_empty() {
        return Err("Сервер ответил, но не вернул ни одной модели. Добавьте идентификаторы моделей вручную.".into());
    }
    Ok(json!({ "models": models }))
}
