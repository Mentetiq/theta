use crate::store;
use crate::util::home_dir;
use serde_json::{json, Value};
use std::fs;
use std::time::Duration;
use tokio::sync::watch;

#[derive(Clone, Debug)]
pub struct BridgeService {
    pub url: String,
    pub password: String,
    pub version: Option<String>,
}

fn encode_uri_component(input: &str) -> String {
    let mut out = String::new();
    for b in input.as_bytes() {
        let c = *b as char;
        if c.is_ascii_alphanumeric() || "-_.!~*'()".contains(c) {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn read_json_file(path: &std::path::Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn service_state_file() -> std::path::PathBuf {
    std::path::Path::new(&home_dir())
        .join(".local")
        .join("state")
        .join("opencode")
        .join("service.json")
}

fn service_config_file() -> std::path::PathBuf {
    std::path::Path::new(&home_dir())
        .join(".config")
        .join("opencode")
        .join("service.json")
}

fn http_client(timeout_secs: u64) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

pub async fn resolve_service(force: bool) -> Option<BridgeService> {
    let _ = force;
    let (override_url, override_pw) = store::get_bridge_override();
    let state = read_json_file(&service_state_file());
    let cfg = read_json_file(&service_config_file());
    let state_url = state
        .as_ref()
        .and_then(|v| v.get("url"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim_end_matches('/').to_string());
    let state_pw = state
        .as_ref()
        .and_then(|v| v.get("password"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let cfg_pw = cfg
        .as_ref()
        .and_then(|v| v.get("password"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let preferred_pw = override_pw.clone().or(state_pw.clone()).or(cfg_pw.clone());
    let client = http_client(4);

    if let Some(url) = &override_url {
        // A custom service URL may only receive the password saved for it (or the
        // local OpenCode password when the override points at the very same origin).
        let pw = override_pw.clone().or_else(|| {
            let same_origin = state_url
                .as_deref()
                .map(|state| crate::util::same_origin(state, url))
                .unwrap_or(false);
            if same_origin {
                state_pw.clone().or(cfg_pw.clone())
            } else {
                None
            }
        });
        if let Some(pw) = &pw {
            if let Ok(res) = client
                .get(format!("{url}/api/info"))
                .basic_auth("opencode", Some(pw))
                .send()
                .await
            {
                if res.status().as_u16() == 200 {
                    let info = res.json::<Value>().await.unwrap_or(Value::Null);
                    return Some(BridgeService {
                        url: url.clone(),
                        password: pw.clone(),
                        version: info
                            .get("version")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                    });
                }
            }
        }
        return None;
    }

    if let (Some(url), Some(pw)) = (state_url, preferred_pw.clone()) {
        if let Ok(res) = client
            .get(format!("{url}/api/info"))
            .basic_auth("opencode", Some(&pw))
            .send()
            .await
        {
            if res.status().as_u16() == 200 {
                let version = state
                    .as_ref()
                    .and_then(|v| v.get("version"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                return Some(BridgeService {
                    url,
                    password: pw,
                    version,
                });
            }
        }
    }
    // Fallback: config service.json sometimes contains password and url.
    if let Some(cfg_v) = cfg.as_ref() {
        if let (Some(url), Some(pw)) = (cfg_v.get("url").and_then(|v| v.as_str()), preferred_pw) {
            let url = url.trim_end_matches('/').to_string();
            if let Ok(res) = client
                .get(format!("{url}/api/info"))
                .basic_auth("opencode", Some(&pw))
                .send()
                .await
            {
                if res.status().as_u16() == 200 {
                    let info = res.json::<Value>().await.unwrap_or(Value::Null);
                    return Some(BridgeService {
                        url,
                        password: pw,
                        version: info
                            .get("version")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                    });
                }
            }
        }
    }
    None
}

#[derive(Clone)]
struct BridgeModelInfo {
    raw: Value,
}

impl BridgeModelInfo {
    fn provider_id(&self) -> &str {
        self.raw
            .get("providerID")
            .and_then(|v| v.as_str())
            .unwrap_or("opencode")
    }
    fn model_id(&self) -> &str {
        self.raw
            .get("modelID")
            .and_then(|v| v.as_str())
            .or_else(|| self.raw.get("id").and_then(|v| v.as_str()))
            .unwrap_or("")
    }
    fn name(&self) -> String {
        self.raw
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    }
    fn key(&self) -> String {
        format!("{}/{}", self.provider_id(), self.model_id())
    }
}

fn infer_bridge_icon(provider_id: &str, model_id: &str, name: &str) -> String {
    let probe = format!("{} {}", model_id, name).to_lowercase();
    if probe.contains("gpt") || probe.contains("codex") || starts_with_o_digit(&probe) {
        return "openai".into();
    }
    for (needles, icon) in [
        (&["claude", "sonnet", "opus", "haiku"][..], "claude"),
        (&["gemini"][..], "gemini"),
        (&["deepseek"][..], "deepseek"),
        (&["qwen"][..], "qwen"),
        (&["glm", "zhipu"][..], "zhipu"),
        (&["kimi", "moonshot"][..], "kimi"),
        (&["minimax"][..], "minimax"),
        (&["grok"][..], "grok"),
        (&["hunyuan"][..], "hunyuan"),
        (&["step"][..], "stepfun"),
        (&["mimo", "xiaomi"][..], "xiaomi"),
        (&["longcat"][..], "longcat"),
        (&["muse"][..], "opencode"),
    ] {
        if needles.iter().any(|n| probe.contains(n)) {
            return icon.to_string();
        }
    }
    if probe.contains("hy")
        && probe
            .chars()
            .collect::<Vec<_>>()
            .windows(3)
            .any(|w| w[0] == 'h' && w[1] == 'y' && w[2].is_ascii_digit())
    {
        return "hunyuan".into();
    }
    if provider_id.contains("opencode") {
        return "opencode".to_string();
    }
    "spark".to_string()
}

fn starts_with_o_digit(text: &str) -> bool {
    let t = text.trim_start();
    let mut chars = t.chars();
    matches!((chars.next(), chars.next()), (Some('o'), Some(c)) if ('1'..='9').contains(&c))
}

fn to_model_config(m: &BridgeModelInfo) -> Value {
    let model_id = m.model_id();
    let name = m.name();
    let icon = infer_bridge_icon(m.provider_id(), model_id, &name);
    let mut cfg = json!({
        "id": m.key(),
        "name": if name.is_empty() { model_id.to_string() } else { name },
        "icon": icon,
    });
    if let Some(variants) = m.raw.get("variants").and_then(|v| v.as_array()) {
        if !variants.is_empty() {
            cfg["reasoning"] = json!(true);
        }
    }
    if let Some(ctx) = m
        .raw
        .get("limit")
        .and_then(|l| l.get("context"))
        .and_then(|v| v.as_f64())
    {
        if ctx > 0.0 {
            cfg["contextLimit"] = json!(ctx.round() as i64);
        }
    }
    if let Some(out) = m
        .raw
        .get("limit")
        .and_then(|l| l.get("output"))
        .and_then(|v| v.as_f64())
    {
        if out > 0.0 {
            cfg["outputLimit"] = json!(out.round() as i64);
        }
    }
    cfg
}

fn dedupe_models(models: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for m in models {
        if m.get("id")
            .and_then(|v| v.as_str())
            .map(|s| s.is_empty())
            .unwrap_or(true)
        {
            continue;
        }
        if out.iter().any(|x| x["id"] == m["id"]) {
            continue;
        }
        out.push(m);
    }
    out
}

async fn api_json(
    client: &reqwest::Client,
    url: &str,
    password: &str,
    method: reqwest::Method,
    body: Option<Value>,
    timeout_secs: u64,
) -> Result<(u16, String), String> {
    let mut req = client
        .request(method, url)
        .basic_auth("opencode", Some(password))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(timeout_secs));
    if let Some(b) = body {
        req = req.json(&b);
    }
    let res = req
        .send()
        .await
        .map_err(|e| format!("Локальный сервис OpenCode не ответил: {e}"))?;
    let status = res.status().as_u16();
    let text = res.text().await.unwrap_or_default();
    Ok((status, text))
}

async fn fetch_models_from_service(
    service: &BridgeService,
    workspace: &str,
) -> Result<(Value, Vec<Value>), String> {
    let client = http_client(10);
    let home = home_dir();
    let dir = encode_uri_component(if workspace.is_empty() {
        &home
    } else {
        workspace
    });
    let info_url = format!("{}/api/info", service.url);
    let def_url = format!(
        "{}/api/model/default?location[directory]={}",
        service.url, dir
    );
    let list_url = format!("{}/api/model?location[directory]={}", service.url, dir);
    let (info_res, def_res, list_res) = tokio::join!(
        api_json(
            &client,
            &info_url,
            &service.password,
            reqwest::Method::GET,
            None,
            5
        ),
        api_json(
            &client,
            &def_url,
            &service.password,
            reqwest::Method::GET,
            None,
            8
        ),
        api_json(
            &client,
            &list_url,
            &service.password,
            reqwest::Method::GET,
            None,
            10
        ),
    );
    let (_, info_text) = info_res?;
    let (def_status, def_text) = def_res?;
    if def_status != 200 {
        return Err(format!("Сервис OpenCode ответил HTTP {def_status}."));
    }
    let info_json: Value = serde_json::from_str(&info_text).unwrap_or(Value::Null);
    let def_json: Value = serde_json::from_str(&def_text).unwrap_or(Value::Null);
    let def_raw = def_json.get("data").filter(|v| v.is_object()).cloned();
    let def = def_raw.map(|raw| BridgeModelInfo { raw });
    let default_key = def.as_ref().map(|d| d.key()).unwrap_or_default();
    let list_json: Value = match list_res {
        Ok((200, text)) => serde_json::from_str(&text).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let list: Vec<BridgeModelInfo> = list_json
        .get("data")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|m| m.is_object())
                .map(|raw| BridgeModelInfo { raw: raw.clone() })
                .collect()
        })
        .unwrap_or_default();
    let mut models: Vec<Value> = Vec::new();
    if let Some(d) = &def {
        models.push(to_model_config(d));
    }
    for m in &list {
        if m.provider_id() == "opencode-go" {
            models.push(to_model_config(m));
        }
    }
    let mut unique = dedupe_models(models);
    if !default_key.is_empty() {
        unique.sort_by_key(|m| {
            if m["id"] == default_key.as_str() {
                0
            } else {
                1
            }
        });
    }
    let version = info_json
        .get("version")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| service.version.clone());
    let bridge = json!({
        "available": !unique.is_empty(),
        "url": service.url,
        "version": version,
        "defaultModel": if default_key.is_empty() { Value::Null } else { json!(default_key) },
        "defaultModelName": def.as_ref().map(|d| d.name()).filter(|n| !n.is_empty()),
        "modelCount": unique.len(),
        "error": if unique.is_empty() { Some("В OpenCode не нашлось доступных чат-моделей.") } else { None },
    });
    Ok((bridge, unique))
}

pub async fn probe_opencode_bridge(workspace: &str) -> Value {
    let Some(service) = resolve_service(true).await else {
        return json!({
            "available": false,
            "modelCount": 0,
            "error": "Локальный сервис OpenCode не найден. Запустите приложение OpenCode и повторите."
        });
    };
    match fetch_models_from_service(&service, workspace).await {
        Ok((bridge, _)) => bridge,
        Err(e) => json!({ "available": false, "modelCount": 0, "error": e }),
    }
}

pub async fn fetch_opencode_models(workspace: &str) -> (Value, Vec<Value>) {
    let Some(service) = resolve_service(true).await else {
        return (
            json!({
                "available": false,
                "modelCount": 0,
                "error": "Локальный сервис OpenCode не найден. Запустите приложение OpenCode и повторите."
            }),
            vec![],
        );
    };
    match fetch_models_from_service(&service, workspace).await {
        Ok((bridge, models)) => (bridge, models),
        Err(e) => (
            json!({ "available": false, "modelCount": 0, "error": e }),
            vec![],
        ),
    }
}

pub async fn connect_opencode_bridge(activate: bool, workspace: &str) -> Value {
    let dir = if workspace.is_empty() {
        home_dir()
    } else {
        workspace.to_string()
    };
    let (bridge, models) = fetch_opencode_models(&dir).await;
    if bridge["available"].as_bool() != Some(true) || models.is_empty() {
        let message = bridge["error"].as_str().unwrap_or("OpenCode не найден. Установите и запустите OpenCode — Theta сам подхватит его модели и подписку.").to_string();
        return json!({ "connected": false, "settings": store::get_public_settings(), "bridge": bridge, "message": message });
    }
    let input = json!({
        "id": "opencode",
        "name": "OpenCode",
        "kind": "opencode",
        "baseUrl": "opencode://local",
        "models": models,
        "source": "bridge",
    });
    if let Err(e) = store::upsert_provider_raw(input) {
        return json!({ "connected": false, "settings": store::get_public_settings(), "bridge": bridge, "message": e });
    }
    if activate {
        let default_key = bridge["defaultModel"].as_str().unwrap_or("");
        let preferred = if !default_key.is_empty() && models.iter().any(|m| m["id"] == default_key)
        {
            default_key.to_string()
        } else {
            models[0]["id"].as_str().unwrap_or("").to_string()
        };
        let _ = store::set_active_model(json!({ "providerId": "opencode", "modelId": preferred }));
    }
    let default_name = bridge["defaultModelName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| models[0]["name"].as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| models[0]["id"].as_str().unwrap_or("").to_string());
    json!({
        "connected": true,
        "settings": store::get_public_settings(),
        "bridge": bridge,
        "message": format!("OpenCode подключён: {} моделей, по умолчанию — {}.", models.len(), default_name),
    })
}

pub async fn generate_via_opencode(
    prompt: &str,
    model_id: &str,
    workspace: &str,
    mut abort_rx: watch::Receiver<bool>,
) -> Result<String, String> {
    let service = resolve_service(true)
        .await
        .ok_or_else(|| "OpenCode сейчас не запущен. Откройте приложение OpenCode или подключите другой провайдер в настройках.".to_string())?;
    let (provider_part, model_name) = model_id.split_once('/').unwrap_or(("", model_id));
    let model = if provider_part.is_empty() {
        Value::Null
    } else {
        json!({ "providerID": provider_part, "id": model_name })
    };
    let home = home_dir();
    let dir = encode_uri_component(if workspace.is_empty() {
        &home
    } else {
        workspace
    });
    let url = format!(
        "{}/api/experimental/generate/text?location[directory]={}",
        service.url, dir
    );
    let client = http_client(310);
    let body = json!({ "prompt": prompt, "model": model });
    let mut attempt = 0;
    loop {
        if *abort_rx.borrow() {
            return Err("__ABORTED__".into());
        }
        let fut = api_json(
            &client,
            &url,
            &service.password,
            reqwest::Method::POST,
            Some(body.clone()),
            305,
        );
        let result = tokio::select! {
            _ = abort_rx.changed() => { return Err("__ABORTED__".into()); }
            r = fut => r,
        };
        let (status, text) = match result {
            Ok(v) => v,
            Err(e) => {
                return Err(format!(
                "Не удалось связаться с локальным OpenCode: {e}. Проверьте, что OpenCode запущен."
            ))
            }
        };
        if status == 404 && attempt == 0 {
            attempt += 1;
            tokio::time::sleep(Duration::from_millis(1800)).await;
            continue;
        }
        if status != 200 {
            let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let raw_message = parsed
                .get("message")
                .and_then(|v| v.as_str())
                .or_else(|| {
                    parsed
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|v| v.as_str())
                })
                .or_else(|| parsed.get("_tag").and_then(|v| v.as_str()))
                .map(|s| s.to_string())
                .unwrap_or_else(|| text.chars().take(500).collect());
            let hint = if status == 404 {
                " Модель не найдена в OpenCode — переподключите OpenCode в настройках."
            } else if status == 401 {
                " Локальный сервис OpenCode отклонил авторизацию — перезапустите OpenCode."
            } else if raw_message.to_lowercase().contains("rate_limit")
                || raw_message.to_lowercase().contains("free usage limit")
            {
                " Бесплатная модель упёрлась в лимит — выберите модель OpenCode Go."
            } else if status == 502 || status == 503 {
                " Провайдер OpenCode временно недоступен."
            } else {
                ""
            };
            return Err(format!("OpenCode: {}{}", raw_message.trim(), hint));
        }
        let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let answer = parsed
            .get("data")
            .and_then(|d| d.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if answer.trim().is_empty() {
            return Err("OpenCode вернул пустой ответ.".into());
        }
        return Ok(answer);
    }
}
