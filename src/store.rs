use crate::util::{collapse_ws, home_dir, new_id, now_ms, truncate_chars, valid_dir};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub struct StoreState {
    pub data_dir: PathBuf,
    pub settings: Value,
    pub settings_file: PathBuf,
    pub sessions_dir: PathBuf,
    pub first_run: bool,
}

static STORE: OnceLock<Mutex<StoreState>> = OnceLock::new();

pub fn store() -> &'static Mutex<StoreState> {
    STORE.get().expect("store not initialized")
}

fn obj_get<'a>(v: &'a Value, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    v.get(key).unwrap_or(&NULL)
}

pub fn default_settings() -> Value {
    json!({
        "theme": "light",
        "colorTheme": "theta",
        "language": "en",
        "accent": "blue",
        "density": "comfortable",
        "fontSize": "normal",
        "chatWidth": "medium",
        "sidebarWidth": "normal",
        "codeFont": "jetbrains",
        "showTimestamps": true,
        "showAvatars": true,
        "showModelBadge": true,
        "animations": true,
        "showTokenHud": true,
        "showMessageTokens": true,
        "showReasoning": true,
        "enterToSend": true,
        "providers": [],
        "activeModel": null,
        "askBeforeEdits": false,
        "askBeforeCommands": true,
        "askBeforeMcp": true,
        "defaultMode": "build",
        "recentWorkspaces": [],
        "lastWorkspace": null,
        "disabledSkills": [],
        "customSkillDirs": [],
        "hiddenSkills": [],
        "customBridges": [],
        "mcpServers": [],
        "projects": [],
        "bridgeAutoConnect": true,
        "bridgeUrl": ""
    })
}

fn normalize_color(value: &str) -> String {
    let c = value.trim();
    if c.len() == 7 && c.starts_with('#') && c.chars().skip(1).all(|ch| ch.is_ascii_hexdigit()) {
        c.to_ascii_lowercase()
    } else {
        String::new()
    }
}

fn normalize_project_icon(value: &str) -> String {
    let icon = value.trim();
    if icon.len() > 220_000 {
        return String::new();
    }
    let lower = icon.to_ascii_lowercase();
    let allowed_prefix = [
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/jpg;base64,",
        "data:image/webp;base64,",
        "data:image/gif;base64,",
    ]
    .iter()
    .any(|p| lower.starts_with(p));
    if allowed_prefix && icon.chars().all(|ch| ch.is_ascii_graphic() || ch == ' ') {
        icon.to_string()
    } else {
        String::new()
    }
}

pub fn normalize_projects(raw: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let Some(arr) = raw.as_array() else {
        return out;
    };
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let path = obj
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if path.is_empty() || path.len() > 1024 || out.iter().any(|p| p["path"] == path) {
            continue;
        }
        let name = collapse_ws(obj.get("name").and_then(|v| v.as_str()).unwrap_or(""));
        let color = normalize_color(obj.get("color").and_then(|v| v.as_str()).unwrap_or(""));
        let icon = normalize_project_icon(obj.get("icon").and_then(|v| v.as_str()).unwrap_or(""));
        out.push(json!({
            "path": path,
            "name": truncate_chars(&name, 60),
            "color": color,
            "icon": icon,
        }));
        if out.len() >= 64 {
            break;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Secrets: Windows DPAPI with base64 fallback

#[cfg(windows)]
fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
    };
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = if protect {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
        let result = slice.to_vec();
        LocalFree(output.pbData as *mut core::ffi::c_void);
        Some(result)
    }
}

#[cfg(not(windows))]
fn dpapi(_data: &[u8], _protect: bool) -> Option<Vec<u8>> {
    None
}

fn local_secret_key() -> Option<[u8; 32]> {
    use std::io::Write;
    let dir = std::path::PathBuf::from(crate::util::app_data_dir());
    std::fs::create_dir_all(&dir).ok()?;
    crate::util::restrict_dir(&dir);
    let file = dir.join("secret.key");
    let read_existing = || {
        std::fs::read(&file).ok().and_then(|bytes| {
            if bytes.len() == 32 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&bytes);
                Some(key)
            } else {
                None
            }
        })
    };
    if let Some(key) = read_existing() {
        crate::util::restrict_file(&file);
        return Some(key);
    }
    let mut key = [0u8; 32];
    key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    key[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(&file) {
        Ok(mut f) => {
            let _ = f.write_all(&key);
            crate::util::restrict_file(&file);
            Some(key)
        }
        Err(_) => {
            // Another instance may have created the key between the read and create.
            read_existing()
        }
    }
}

fn encrypt_local(key: &str) -> Option<String> {
    use chacha20poly1305::aead::{Aead, KeyInit};
    use chacha20poly1305::{ChaCha20Poly1305, Nonce};
    let key_bytes = local_secret_key()?;
    let cipher = ChaCha20Poly1305::new_from_slice(&key_bytes).ok()?;
    let raw = uuid::Uuid::new_v4();
    let nonce_bytes = &raw.as_bytes()[..12];
    let ct = cipher
        .encrypt(Nonce::from_slice(nonce_bytes), key.as_bytes())
        .ok()?;
    let mut out = nonce_bytes.to_vec();
    out.extend_from_slice(&ct);
    Some(format!("enc2:{}", B64.encode(out)))
}

fn decrypt_local(rest: &str) -> Option<String> {
    use chacha20poly1305::aead::{Aead, KeyInit};
    use chacha20poly1305::{ChaCha20Poly1305, Nonce};
    let raw = B64.decode(rest).ok()?;
    if raw.len() < 12 {
        return None;
    }
    let key_bytes = local_secret_key()?;
    let cipher = ChaCha20Poly1305::new_from_slice(&key_bytes).ok()?;
    let pt = cipher
        .decrypt(Nonce::from_slice(&raw[..12]), &raw[12..])
        .ok()?;
    String::from_utf8(pt).ok()
}

pub fn encrypt_key(key: &str) -> String {
    if cfg!(target_os = "windows") {
        if let Some(enc) = dpapi(key.as_bytes(), true) {
            return format!("enc:{}", B64.encode(enc));
        }
    }
    if let Some(enc) = encrypt_local(key) {
        return enc;
    }
    format!("b64:{}", B64.encode(key.as_bytes()))
}

pub fn decrypt_key(enc: Option<&str>) -> Option<String> {
    let enc = enc?;
    if let Some(rest) = enc.strip_prefix("enc2:") {
        return decrypt_local(rest);
    }
    if let Some(rest) = enc.strip_prefix("enc:") {
        let raw = B64.decode(rest).ok()?;
        let dec = dpapi(&raw, false)?;
        return String::from_utf8(dec).ok();
    }
    if let Some(rest) = enc.strip_prefix("b64:") {
        let raw = B64.decode(rest).ok()?;
        return String::from_utf8(raw).ok();
    }
    Some(enc.to_string())
}

fn key_hint(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 4 {
        "••••".to_string()
    } else {
        format!(
            "••••{}",
            chars[chars.len() - 4..].iter().collect::<String>()
        )
    }
}

// ---------------------------------------------------------------------------
// Init & normalization

fn normalize_stored_settings(s: &mut Value) {
    let defaults = default_settings();
    if !s.is_object() {
        *s = defaults;
        return;
    }
    let obj = s.as_object_mut().unwrap();
    for (k, dv) in defaults.as_object().unwrap() {
        if !obj.contains_key(k) {
            obj.insert(k.clone(), dv.clone());
        }
    }
    // Migrate legacy plaintext secrets into encrypted fields and strip any raw copies.
    if let Some(providers) = obj.get_mut("providers").and_then(|v| v.as_array_mut()) {
        for p in providers.iter_mut() {
            let Some(pobj) = p.as_object_mut() else {
                continue;
            };
            let raw = pobj
                .remove("apiKey")
                .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty());
            if let Some(raw) = raw {
                if !pobj.contains_key("apiKeyEnc") {
                    pobj.insert("apiKeyEnc".to_string(), json!(encrypt_key(&raw)));
                }
            }
        }
    }
    let raw_bridge_pw = obj
        .remove("bridgePassword")
        .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty());
    if let Some(raw) = raw_bridge_pw {
        if !obj.contains_key("bridgePasswordEnc") {
            obj.insert("bridgePasswordEnc".to_string(), json!(encrypt_key(&raw)));
        }
    }
    let allowed = |k: &str, list: &[&str], def: &str, obj: &mut Map<String, Value>| {
        let ok = obj
            .get(k)
            .and_then(|v| v.as_str())
            .map(|v| list.contains(&v))
            .unwrap_or(false);
        if !ok {
            obj.insert(k.to_string(), json!(def));
        }
    };
    allowed("theme", &["system", "light", "dark"], "light", obj);
    allowed(
        "accent",
        &["blue", "violet", "emerald", "amber", "rose"],
        "blue",
        obj,
    );
    allowed("density", &["comfortable", "compact"], "comfortable", obj);
    allowed(
        "language",
        &[
            "en", "ru", "es", "de", "fr", "pt", "it", "zh", "ja", "ko", "tr", "uk", "pl",
        ],
        "en",
        obj,
    );
    allowed("fontSize", &["small", "normal", "large"], "normal", obj);
    allowed("chatWidth", &["narrow", "medium", "wide"], "medium", obj);
    allowed("sidebarWidth", &["narrow", "normal", "wide"], "normal", obj);
    allowed(
        "codeFont",
        &["jetbrains", "consolas", "cascadia"],
        "jetbrains",
        obj,
    );
    for k in [
        "showTimestamps",
        "showAvatars",
        "showModelBadge",
        "animations",
        "showTokenHud",
        "showMessageTokens",
        "showReasoning",
        "enterToSend",
        "askBeforeEdits",
        "askBeforeCommands",
        "askBeforeMcp",
        "bridgeAutoConnect",
    ] {
        if !obj.get(k).map(|v| v.is_boolean()).unwrap_or(false) {
            let dv = defaults.get(k).cloned().unwrap_or(json!(true));
            obj.insert(k.to_string(), dv);
        }
    }
    let bridge_url = obj
        .get("bridgeUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .trim_end_matches('/')
        .to_string();
    obj.insert("bridgeUrl".to_string(), json!(bridge_url));
    if !obj.get("providers").map(|v| v.is_array()).unwrap_or(false) {
        obj.insert("providers".to_string(), json!([]));
    }
    if !obj
        .get("recentWorkspaces")
        .map(|v| v.is_array())
        .unwrap_or(false)
    {
        obj.insert("recentWorkspaces".to_string(), json!([]));
    }
    // Color theme id (validated softly; unknown ids fall back to Theta in the UI).
    let color_theme = obj
        .get("colorTheme")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    obj.insert(
        "colorTheme".to_string(),
        json!(if color_theme.is_empty() || color_theme.len() > 40 {
            "theta".to_string()
        } else {
            color_theme
        }),
    );
    // Disabled skills and extra skill directories.
    let disabled: Vec<String> = obj
        .get("disabledSkills")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    obj.insert("disabledSkills".to_string(), json!(disabled));
    let dirs: Vec<String> = obj
        .get("customSkillDirs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| {
                    x.as_str()
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| s.to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    obj.insert("customSkillDirs".to_string(), json!(dirs));
    let projects = normalize_projects(obj.get("projects").unwrap_or(&Value::Null));
    obj.insert("projects".to_string(), Value::Array(projects));
    let hidden: Vec<String> = obj
        .get("hiddenSkills")
        .and_then(|v| v.as_array())
        .map(|arr| {
            let mut seen = std::collections::HashSet::new();
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_lowercase()))
                .filter(|s| !s.is_empty() && seen.insert(s.clone()))
                .collect()
        })
        .unwrap_or_default();
    obj.insert("hiddenSkills".to_string(), json!(hidden));
    obj.remove("skills");
    // Custom CLI bridges.
    let mut bridges = Vec::new();
    if let Some(arr) = obj.get("customBridges").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(b) = normalize_custom_bridge(item) {
                if !bridges.iter().any(|x: &Value| x["id"] == b["id"]) {
                    bridges.push(b);
                }
            }
        }
    }
    obj.insert("customBridges".to_string(), Value::Array(bridges));
    // MCP servers
    let mut servers = Vec::new();
    if let Some(arr) = obj.get("mcpServers").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(s) = normalize_mcp_server(item) {
                let dup = servers.iter().any(|x: &Value| x["id"] == s["id"]);
                if !dup {
                    servers.push(s);
                }
            }
        }
    }
    obj.insert("mcpServers".to_string(), Value::Array(servers));
}

pub fn normalize_mcp_server(raw: &Value) -> Option<Value> {
    if !raw.is_object() {
        return None;
    }
    let name = truncate_chars(
        &collapse_ws(obj_get(raw, "name").as_str().unwrap_or("")),
        60,
    );
    if name.is_empty() {
        return None;
    }
    let transport = match obj_get(raw, "transport").as_str().unwrap_or("stdio") {
        "http" => "http",
        "stdio" => "stdio",
        _ => "stdio",
    };
    let command = truncate_chars(obj_get(raw, "command").as_str().unwrap_or("").trim(), 2000);
    let url = truncate_chars(
        obj_get(raw, "url")
            .as_str()
            .unwrap_or("")
            .trim()
            .trim_end_matches('/'),
        2000,
    );
    if transport == "stdio" && command.is_empty() {
        return None;
    }
    if transport == "http" && !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }
    let id_ok = obj_get(raw, "id")
        .as_str()
        .map(|s| {
            (4..=80).contains(&s.len())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
        .unwrap_or(false);
    let id = if id_ok {
        obj_get(raw, "id").as_str().unwrap().to_string()
    } else {
        format!("mcp-{}", &new_id()[..8])
    };
    let now = now_ms();
    let mut out = json!({
        "id": id,
        "name": name,
        "transport": transport,
        "enabled": obj_get(raw, "enabled").as_bool().unwrap_or(true),
        "createdAt": obj_get(raw, "createdAt").as_i64().unwrap_or(now),
        "updatedAt": obj_get(raw, "updatedAt").as_i64().unwrap_or(now),
    });
    if transport == "stdio" {
        out["command"] = json!(command);
    } else {
        out["url"] = json!(url);
    }
    Some(out)
}

fn write_json_atomic(file: &Path, data: &Value) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        crate::util::restrict_dir(dir);
    }
    let text = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    fs::write(file, text).map_err(|e| e.to_string())?;
    crate::util::restrict_file(file);
    Ok(())
}

pub fn init_store(data_dir: &str) {
    crate::skills::init_data_dir(data_dir);
    let data_dir = PathBuf::from(data_dir);
    let settings_file = data_dir.join("settings.json");
    let sessions_dir = data_dir.join("sessions");
    let _ = fs::create_dir_all(&sessions_dir);
    crate::util::restrict_dir(&data_dir);
    crate::util::restrict_dir(&sessions_dir);
    let first_run = !settings_file.exists();
    let mut settings = default_settings();
    if !first_run {
        if let Ok(text) = fs::read_to_string(&settings_file) {
            match serde_json::from_str::<Value>(&text) {
                Ok(v) => {
                    settings = v;
                }
                Err(_) => {
                    let _ = fs::copy(
                        &settings_file,
                        data_dir.join(format!("settings.json.broken.{}", now_ms())),
                    );
                }
            }
        }
    }
    normalize_stored_settings(&mut settings);
    let hidden_for_seed: Vec<String> = settings["hiddenSkills"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    crate::skills::seed_bundled_skills(&hidden_for_seed);
    if first_run {
        let _ = write_json_atomic(&settings_file, &settings);
    }
    let _ = STORE.set(Mutex::new(StoreState {
        data_dir,
        settings,
        settings_file,
        sessions_dir,
        first_run,
    }));
}

pub fn data_dir() -> String {
    store()
        .lock()
        .unwrap()
        .data_dir
        .to_string_lossy()
        .to_string()
}

pub fn sessions_dir() -> PathBuf {
    store().lock().unwrap().sessions_dir.clone()
}

pub fn is_first_run() -> bool {
    store().lock().unwrap().first_run
}

fn save_settings_locked(st: &StoreState) {
    let _ = write_json_atomic(&st.settings_file, &st.settings);
}

fn provider_public(p: &Value) -> Value {
    let mut out = p.clone();
    if let Some(obj) = out.as_object_mut() {
        obj.remove("apiKey");
        let key = obj
            .remove("apiKeyEnc")
            .and_then(|v| v.as_str().map(|s| s.to_string()));
        let api_key = decrypt_key(key.as_deref());
        obj.insert("hasKey".to_string(), json!(api_key.is_some()));
        if let Some(k) = api_key.as_deref() {
            obj.insert("keyHint".to_string(), json!(key_hint(k)));
        } else {
            obj.remove("keyHint");
        }
    }
    out
}

fn public_settings_base(st: &StoreState) -> Value {
    let mut pubv = st.settings.clone();
    let providers: Vec<Value> = pubv
        .get("providers")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().map(provider_public).collect())
        .unwrap_or_default();
    if let Some(obj) = pubv.as_object_mut() {
        obj.insert("providers".to_string(), Value::Array(providers));
        obj.insert(
            "hasBridgePassword".to_string(),
            json!(obj.contains_key("bridgePasswordEnc")),
        );
        obj.remove("bridgePasswordEnc");
        obj.remove("bridgePassword");
        obj.remove("apiKeyEnc");
        obj.remove("apiKey");
    }
    pubv
}

fn skills_workspace(settings: &Value) -> String {
    if let Some(lw) = settings.get("lastWorkspace").and_then(|v| v.as_str()) {
        if valid_dir(lw) {
            return lw.to_string();
        }
    }
    if let Ok(env_ws) = std::env::var("THETA_WORKSPACE") {
        if valid_dir(env_ws.trim()) {
            return env_ws.trim().to_string();
        }
    }
    String::new()
}

pub fn public_settings_from(st: &StoreState) -> Value {
    let mut pubv = public_settings_base(st);
    let disabled: Vec<String> = pubv
        .get("disabledSkills")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let dirs: Vec<String> = pubv
        .get("customSkillDirs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let hidden: Vec<String> = pubv
        .get("hiddenSkills")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let ws = skills_workspace(&pubv);
    let skills = crate::skills::discover_skills(&ws, &disabled, &dirs, &hidden);
    pubv["skills"] = Value::Array(skills);
    pubv["archivedSkills"] = Value::Array(crate::skills::list_archived_skills());
    pubv
}

pub fn get_public_settings() -> Value {
    let st = store().lock().unwrap();
    public_settings_from(&st)
}

fn get_default_base_url(kind: &str) -> &'static str {
    match kind {
        "anthropic" => "https://api.anthropic.com",
        "google" => "https://generativelanguage.googleapis.com",
        "opencode" => "opencode://local",
        _ => "https://api.openai.com/v1",
    }
}

pub fn default_base_url(kind: &str) -> String {
    get_default_base_url(kind).to_string()
}

fn sanitize_models(raw: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    if let Some(arr) = raw.as_array() {
        for item in arr {
            if !item.is_object() {
                continue;
            }
            let id = obj_get(item, "id")
                .as_str()
                .unwrap_or("")
                .trim()
                .to_string();
            if id.is_empty() || out.iter().any(|m| m["id"] == id) {
                continue;
            }
            let mut m = json!({ "id": id });
            if let Some(n) = item
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                m["name"] = json!(n);
            }
            if let Some(n) = item
                .get("icon")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                m["icon"] = json!(n);
            }
            for k in ["contextLimit", "outputLimit"] {
                if let Some(n) = item.get(k).and_then(|v| v.as_f64()).filter(|n| *n > 0.0) {
                    m[k] = json!(n.round() as i64);
                }
            }
            if let Some(b) = item.get("reasoning").and_then(|v| v.as_bool()) {
                m["reasoning"] = json!(b);
            }
            out.push(m);
        }
    }
    out
}

fn make_provider_id(st: &StoreState, name: &str) -> String {
    let base: String = name
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(24)
        .collect::<String>();
    let base = if base.is_empty() {
        "provider".to_string()
    } else {
        base
    };
    let mut id = base.clone();
    let mut n = 2;
    let exists = |id: &str| {
        st.settings["providers"]
            .as_array()
            .map(|arr| arr.iter().any(|p| p["id"] == id))
            .unwrap_or(false)
    };
    while exists(&id) {
        id = format!("{}-{}", base, n);
        n += 1;
    }
    id
}

fn save_provider_locked(st: &mut StoreState, input: &Value) -> Result<Value, String> {
    let name = collapse_ws(obj_get(input, "name").as_str().unwrap_or(""));
    if name.is_empty() {
        return Err("Укажите название провайдера.".into());
    }
    let kind = obj_get(input, "kind").as_str().unwrap_or("openai");
    if !["openai", "anthropic", "google", "opencode", "bridge"].contains(&kind) {
        return Err("Неизвестный тип API.".into());
    }
    let mut base_url = obj_get(input, "baseUrl")
        .as_str()
        .unwrap_or("")
        .trim()
        .trim_end_matches('/')
        .to_string();
    if kind == "opencode" {
        base_url = default_base_url("opencode");
    } else if kind == "bridge" {
        if !base_url.starts_with("bridge://") {
            let pid = obj_get(input, "id").as_str().unwrap_or("").trim();
            if pid.is_empty() {
                return Err("Не указан идентификатор моста.".into());
            }
            base_url = format!("bridge://{pid}");
        }
    } else {
        if base_url.is_empty() {
            base_url = default_base_url(kind);
        }
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            base_url = format!("https://{base_url}");
        }
        if reqwest::Url::parse(&base_url).is_err() {
            return Err("Base URL должен быть корректным http(s)-адресом.".into());
        }
        crate::util::validate_api_base_url(&base_url)?;
    }
    let models = sanitize_models(obj_get(input, "models"));
    if models.is_empty() {
        return Err("Добавьте хотя бы одну модель.".into());
    }
    let input_id = obj_get(input, "id")
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let providers = st.settings["providers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let existing_idx = if input_id.is_empty() {
        None
    } else {
        providers.iter().position(|p| p["id"] == input_id)
    };
    let existing = existing_idx.map(|i| providers[i].clone());
    let now = now_ms();
    let id = existing
        .as_ref()
        .and_then(|p| p["id"].as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| {
            if input_id.is_empty() {
                make_provider_id(st, &name)
            } else {
                input_id.clone()
            }
        });
    // Never carry a stored API key over to a different scheme/host/port:
    // changing the Base URL to another origin must require re-entering the key.
    let base_origin_changed = existing
        .as_ref()
        .map(|p| {
            let old = p["baseUrl"].as_str().unwrap_or("");
            !old.is_empty() && !crate::util::same_origin(old, &base_url)
        })
        .unwrap_or(false);
    let mut api_key_enc = if base_origin_changed {
        None
    } else {
        existing.as_ref().and_then(|p| p.get("apiKeyEnc").cloned())
    };
    let new_key = obj_get(input, "apiKey")
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    if !new_key.is_empty() && kind != "opencode" && kind != "bridge" {
        api_key_enc = Some(json!(encrypt_key(&new_key)));
    }
    if kind == "opencode" || kind == "bridge" {
        api_key_enc = None;
    }
    let transport = if kind == "openai" {
        match obj_get(input, "transport").as_str().unwrap_or("") {
            "chat" => Some("chat"),
            "responses" => Some("responses"),
            "auto" => Some("auto"),
            _ => existing
                .as_ref()
                .and_then(|p| p.get("transport"))
                .and_then(|v| v.as_str())
                .or(Some("auto")),
        }
    } else {
        None
    };
    let source = if kind == "opencode" || kind == "bridge" {
        "bridge".to_string()
    } else {
        existing
            .as_ref()
            .and_then(|p| p.get("source"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| {
                input
                    .get("source")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| "manual".to_string())
    };
    let mut provider = json!({
        "id": id,
        "name": name,
        "kind": kind,
        "baseUrl": base_url,
        "models": models,
        "source": source,
        "createdAt": existing.as_ref().and_then(|p| p.get("createdAt")).and_then(|v| v.as_i64()).unwrap_or(now),
        "updatedAt": now,
    });
    if let Some(t) = transport {
        provider["transport"] = json!(t);
    }
    if let Some(k) = api_key_enc {
        provider["apiKeyEnc"] = k;
    }
    let mut providers = providers;
    if let Some(i) = existing_idx {
        providers[i] = provider.clone();
    } else {
        providers.push(provider.clone());
    }
    st.settings["providers"] = Value::Array(providers);
    let active = st
        .settings
        .get("activeModel")
        .cloned()
        .unwrap_or(Value::Null);
    let active_provider = active
        .get("providerId")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if active_provider == id {
        let active_model = active.get("modelId").and_then(|v| v.as_str()).unwrap_or("");
        let still = provider["models"]
            .as_array()
            .map(|arr| arr.iter().any(|m| m["id"] == active_model))
            .unwrap_or(false);
        if !still {
            st.settings["activeModel"] =
                json!({ "providerId": id, "modelId": provider["models"][0]["id"] });
        }
    }
    if st.settings["activeModel"].is_null() {
        st.settings["activeModel"] =
            json!({ "providerId": id, "modelId": provider["models"][0]["id"] });
    }
    save_settings_locked(st);
    Ok(provider)
}

pub fn save_provider(input: &Value) -> Result<Value, String> {
    let mut st = store().lock().unwrap();
    save_provider_locked(&mut st, input)?;
    Ok(public_settings_from(&st))
}

pub fn upsert_provider_raw(input: Value) -> Result<(), String> {
    let mut st = store().lock().unwrap();
    save_provider_locked(&mut st, &input)?;
    Ok(())
}

pub fn delete_provider(id: &str) -> Value {
    let mut st = store().lock().unwrap();
    let arr = st.settings["providers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let filtered: Vec<Value> = arr.into_iter().filter(|p| p["id"] != id).collect();
    st.settings["providers"] = Value::Array(filtered);
    let active_provider = st.settings["activeModel"]
        .get("providerId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if active_provider == id {
        st.settings["activeModel"] = Value::Null;
        fix_active_model_locked(&mut st);
    }
    save_settings_locked(&st);
    public_settings_from(&st)
}

fn fix_active_model_locked(st: &mut StoreState) {
    let providers = st.settings["providers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if let Some(first) = providers.iter().find(|p| {
        p["models"]
            .as_array()
            .map(|m| !m.is_empty())
            .unwrap_or(false)
    }) {
        st.settings["activeModel"] =
            json!({ "providerId": first["id"], "modelId": first["models"][0]["id"] });
    } else {
        st.settings["activeModel"] = Value::Null;
    }
}

pub fn set_active_model(model: Value) -> Result<Value, String> {
    let mut st = store().lock().unwrap();
    if model.is_null() {
        st.settings["activeModel"] = Value::Null;
    } else {
        let pid = model
            .get("providerId")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let mid = model.get("modelId").and_then(|v| v.as_str()).unwrap_or("");
        if resolve_model_locked(&st, pid, mid).is_none() {
            return Err("Выбранная модель недоступна.".into());
        }
        st.settings["activeModel"] = json!({ "providerId": pid, "modelId": mid });
    }
    save_settings_locked(&st);
    Ok(public_settings_from(&st))
}

pub fn get_runtime_provider_locked(st: &StoreState, id: &str) -> Option<Value> {
    let p = st.settings["providers"]
        .as_array()?
        .iter()
        .find(|p| p["id"] == id)?
        .clone();
    let mut rt = p;
    let key = decrypt_key(rt.get("apiKeyEnc").and_then(|v| v.as_str()));
    if let Some(obj) = rt.as_object_mut() {
        obj.remove("apiKeyEnc");
        if let Some(k) = key {
            obj.insert("apiKey".into(), json!(k));
        }
    }
    Some(rt)
}

pub fn get_runtime_provider(id: &str) -> Option<Value> {
    let st = store().lock().unwrap();
    get_runtime_provider_locked(&st, id)
}

pub fn resolve_model_locked(
    st: &StoreState,
    provider_id: &str,
    model_id: &str,
) -> Option<(Value, Value)> {
    let provider = get_runtime_provider_locked(st, provider_id)?;
    let model = provider["models"]
        .as_array()?
        .iter()
        .find(|m| m["id"] == model_id)?
        .clone();
    Some((provider, model))
}

pub fn resolve_model(provider_id: &str, model_id: &str) -> Option<(Value, Value)> {
    let st = store().lock().unwrap();
    resolve_model_locked(&st, provider_id, model_id)
}

pub fn update_settings(patch: &Value) -> Value {
    let mut st = store().lock().unwrap();
    if !patch.is_object() {
        return public_settings_from(&st);
    }
    let theme = patch.get("theme").and_then(|v| v.as_str());
    if matches!(theme, Some("system") | Some("light") | Some("dark")) {
        st.settings["theme"] = json!(theme.unwrap());
    }
    if let Some(v) = patch.get("colorTheme").and_then(|v| v.as_str()) {
        let clean = v.trim();
        if !clean.is_empty()
            && clean.len() <= 40
            && clean
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            st.settings["colorTheme"] = json!(clean);
        }
    }
    if let Some(v) = patch.get("language").and_then(|v| v.as_str()) {
        if [
            "en", "ru", "es", "de", "fr", "pt", "it", "zh", "ja", "ko", "tr", "uk", "pl",
        ]
        .contains(&v)
        {
            st.settings["language"] = json!(v);
        }
    }
    if let Some(v) = patch.get("accent").and_then(|v| v.as_str()) {
        if ["blue", "violet", "emerald", "amber", "rose"].contains(&v) {
            st.settings["accent"] = json!(v);
        }
    }
    if let Some(v) = patch.get("density").and_then(|v| v.as_str()) {
        if ["comfortable", "compact"].contains(&v) {
            st.settings["density"] = json!(v);
        }
    }
    if let Some(v) = patch.get("fontSize").and_then(|v| v.as_str()) {
        if ["small", "normal", "large"].contains(&v) {
            st.settings["fontSize"] = json!(v);
        }
    }
    if let Some(v) = patch.get("chatWidth").and_then(|v| v.as_str()) {
        if ["narrow", "medium", "wide"].contains(&v) {
            st.settings["chatWidth"] = json!(v);
        }
    }
    if let Some(v) = patch.get("sidebarWidth").and_then(|v| v.as_str()) {
        if ["narrow", "normal", "wide"].contains(&v) {
            st.settings["sidebarWidth"] = json!(v);
        }
    }
    if let Some(v) = patch.get("codeFont").and_then(|v| v.as_str()) {
        if ["jetbrains", "consolas", "cascadia"].contains(&v) {
            st.settings["codeFont"] = json!(v);
        }
    }
    for k in [
        "showTimestamps",
        "showAvatars",
        "showModelBadge",
        "animations",
        "showTokenHud",
        "showMessageTokens",
        "showReasoning",
        "enterToSend",
        "askBeforeEdits",
        "askBeforeCommands",
        "askBeforeMcp",
    ] {
        if let Some(v) = patch.get(k).and_then(|v| v.as_bool()) {
            st.settings[k] = json!(v);
        }
    }
    if let Some(v) = patch.get("defaultMode").and_then(|v| v.as_str()) {
        if v == "build" || v == "plan" {
            st.settings["defaultMode"] = json!(v);
        }
    }
    if patch.get("activeModel").is_some() {
        if patch["activeModel"].is_null() {
            st.settings["activeModel"] = Value::Null;
        } else if let (Some(pid), Some(mid)) = (
            patch["activeModel"]
                .get("providerId")
                .and_then(|v| v.as_str()),
            patch["activeModel"].get("modelId").and_then(|v| v.as_str()),
        ) {
            if resolve_model_locked(&st, pid, mid).is_some() {
                st.settings["activeModel"] = json!({ "providerId": pid, "modelId": mid });
            }
        }
    }
    if patch.get("lastWorkspace").is_some() {
        match patch["lastWorkspace"].as_str() {
            Some(v) if !v.trim().is_empty() => st.settings["lastWorkspace"] = json!(v),
            _ => st.settings["lastWorkspace"] = Value::Null,
        }
    }
    if let Some(arr) = patch.get("recentWorkspaces").and_then(|v| v.as_array()) {
        let mut out: Vec<String> = Vec::new();
        for x in arr {
            if let Some(s) = x.as_str() {
                if !s.trim().is_empty() && !out.contains(&s.to_string()) {
                    out.push(s.to_string());
                }
            }
        }
        out.truncate(12);
        st.settings["recentWorkspaces"] = json!(out);
    }
    if patch.get("projects").is_some() {
        st.settings["projects"] = Value::Array(normalize_projects(&patch["projects"]));
    }
    save_settings_locked(&st);
    public_settings_from(&st)
}

pub fn remember_workspace(workspace: &str) -> Value {
    let mut st = store().lock().unwrap();
    let mut recent: Vec<String> = st.settings["recentWorkspaces"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    recent.retain(|p| p != workspace);
    recent.insert(0, workspace.to_string());
    recent.truncate(12);
    st.settings["lastWorkspace"] = json!(workspace);
    st.settings["recentWorkspaces"] = json!(recent);
    save_settings_locked(&st);
    public_settings_from(&st)
}

pub fn set_imported_opencode_at(ts: i64) {
    let mut st = store().lock().unwrap();
    st.settings["importedOpencodeAt"] = json!(ts);
    save_settings_locked(&st);
}

// ---------------------------------------------------------------------------
// Skills settings & custom CLI bridges

pub fn get_skill_settings() -> (Vec<String>, Vec<String>, Vec<String>) {
    let st = store().lock().unwrap();
    let disabled: Vec<String> = st.settings["disabledSkills"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let dirs: Vec<String> = st.settings["customSkillDirs"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let hidden: Vec<String> = st.settings["hiddenSkills"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    (disabled, dirs, hidden)
}

pub fn hide_skill_name(name: &str) {
    let key = name.trim().to_lowercase();
    if key.is_empty() {
        return;
    }
    let mut st = store().lock().unwrap();
    let mut hidden: Vec<String> = st.settings["hiddenSkills"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if !hidden.iter().any(|h| h == &key) {
        hidden.push(key);
    }
    st.settings["hiddenSkills"] = json!(hidden);
    save_settings_locked(&st);
}

pub fn unhide_skill_name(name: &str) {
    let key = name.trim().to_lowercase();
    if key.is_empty() {
        return;
    }
    let mut st = store().lock().unwrap();
    let mut hidden: Vec<String> = st.settings["hiddenSkills"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let before = hidden.len();
    hidden.retain(|h| h != &key);
    if hidden.len() != before {
        st.settings["hiddenSkills"] = json!(hidden);
        save_settings_locked(&st);
    }
}

pub fn set_skill_enabled(id: &str, enabled: bool) {
    let mut st = store().lock().unwrap();
    let mut disabled: Vec<String> = st.settings["disabledSkills"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    disabled.retain(|x| x != id);
    if !enabled {
        disabled.push(id.to_string());
    }
    st.settings["disabledSkills"] = json!(disabled);
    save_settings_locked(&st);
}

pub fn remove_disabled_skill(id: &str) {
    let mut st = store().lock().unwrap();
    let mut disabled: Vec<String> = st.settings["disabledSkills"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    disabled.retain(|x| x != id);
    st.settings["disabledSkills"] = json!(disabled);
    save_settings_locked(&st);
}

pub fn add_custom_skill_dir(dir: &str) {
    let mut st = store().lock().unwrap();
    let mut dirs: Vec<String> = st.settings["customSkillDirs"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if !dirs.iter().any(|d| d == dir) {
        dirs.push(dir.to_string());
    }
    st.settings["customSkillDirs"] = json!(dirs);
    save_settings_locked(&st);
}

pub fn remove_custom_skill_dir(dir: &str) {
    let mut st = store().lock().unwrap();
    let mut dirs: Vec<String> = st.settings["customSkillDirs"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    dirs.retain(|d| d != dir);
    st.settings["customSkillDirs"] = json!(dirs);
    save_settings_locked(&st);
}

pub fn normalize_custom_bridge(raw: &Value) -> Option<Value> {
    if !raw.is_object() {
        return None;
    }
    let name = truncate_chars(
        &collapse_ws(obj_get(raw, "name").as_str().unwrap_or("")),
        60,
    );
    let command = truncate_chars(obj_get(raw, "command").as_str().unwrap_or("").trim(), 2000);
    if name.is_empty() || command.is_empty() {
        return None;
    }
    let id_ok = obj_get(raw, "id")
        .as_str()
        .map(|s| {
            (3..=40).contains(&s.len())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
        .unwrap_or(false);
    let id = if id_ok {
        obj_get(raw, "id").as_str().unwrap().to_string()
    } else {
        format!("br-{}", &new_id()[..8])
    };
    let now = now_ms();
    Some(json!({
        "id": id,
        "name": name,
        "command": command,
        "enabled": obj_get(raw, "enabled").as_bool().unwrap_or(true),
        "createdAt": obj_get(raw, "createdAt").as_i64().unwrap_or(now),
        "updatedAt": obj_get(raw, "updatedAt").as_i64().unwrap_or(now),
    }))
}

fn bridge_provider_id(bridge_id: &str) -> String {
    format!("bridge-{bridge_id}")
}

fn remove_provider_locked(st: &mut StoreState, provider_id: &str) {
    let arr = st.settings["providers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let filtered: Vec<Value> = arr.into_iter().filter(|p| p["id"] != provider_id).collect();
    st.settings["providers"] = Value::Array(filtered);
    let active_provider = st.settings["activeModel"]
        .get("providerId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if active_provider == provider_id {
        st.settings["activeModel"] = Value::Null;
        fix_active_model_locked(st);
    }
}

fn sync_bridge_provider_locked(st: &mut StoreState, bridge: &Value) -> Result<(), String> {
    let id = bridge["id"].as_str().unwrap_or("");
    let pid = bridge_provider_id(id);
    let enabled = bridge["enabled"].as_bool().unwrap_or(true);
    if !enabled {
        remove_provider_locked(st, &pid);
        return Ok(());
    }
    let name = bridge["name"].as_str().unwrap_or("Мост");
    let input = json!({
        "id": pid,
        "name": format!("Мост · {name}"),
        "kind": "bridge",
        "baseUrl": format!("bridge://{id}"),
        "source": "bridge",
        "models": [{ "id": format!("bridge/{id}"), "name": name, "contextLimit": 128000 }],
    });
    save_provider_locked(st, &input)?;
    Ok(())
}

pub fn save_custom_bridge(input: &Value) -> Result<Value, String> {
    let mut st = store().lock().unwrap();
    if !input.is_object() {
        return Err("Некорректные данные моста.".into());
    }
    let name = truncate_chars(
        &collapse_ws(obj_get(input, "name").as_str().unwrap_or("")),
        60,
    );
    let command = truncate_chars(
        obj_get(input, "command").as_str().unwrap_or("").trim(),
        2000,
    );
    if name.is_empty() {
        return Err("Укажите название моста.".into());
    }
    if command.is_empty() {
        return Err("Укажите команду запуска моста.".into());
    }
    let now = now_ms();
    let input_id = obj_get(input, "id")
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let valid_id = (3..=40).contains(&input_id.len())
        && input_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let mut bridges = st.settings["customBridges"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let idx = if valid_id {
        bridges.iter().position(|b| b["id"] == input_id)
    } else {
        None
    };
    let id = if let Some(i) = idx {
        bridges[i]["id"].as_str().unwrap_or("").to_string()
    } else if valid_id {
        input_id
    } else {
        format!("br-{}", &new_id()[..8])
    };
    let existing = idx.map(|i| bridges[i].clone());
    let bridge = json!({
        "id": id,
        "name": name,
        "command": command,
        "enabled": input.get("enabled").and_then(|v| v.as_bool()).or_else(|| existing.as_ref().and_then(|e| e.get("enabled")).and_then(|v| v.as_bool())).unwrap_or(true),
        "createdAt": existing.as_ref().and_then(|e| e.get("createdAt")).and_then(|v| v.as_i64()).unwrap_or(now),
        "updatedAt": now,
    });
    if let Some(i) = idx {
        bridges[i] = bridge.clone();
    } else {
        if bridges.len() >= 24 {
            return Err("Достигнут лимит пользовательских мостов (24).".into());
        }
        bridges.push(bridge.clone());
    }
    st.settings["customBridges"] = Value::Array(bridges);
    sync_bridge_provider_locked(&mut st, &bridge)?;
    save_settings_locked(&st);
    Ok(public_settings_from(&st))
}

pub fn delete_custom_bridge(id: &str) -> Value {
    let mut st = store().lock().unwrap();
    let arr: Vec<Value> = st.settings["customBridges"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|b| b["id"] != id)
        .collect();
    st.settings["customBridges"] = Value::Array(arr);
    remove_provider_locked(&mut st, &bridge_provider_id(id));
    save_settings_locked(&st);
    public_settings_from(&st)
}

pub fn toggle_custom_bridge(id: &str, enabled: bool) -> Result<Value, String> {
    let mut st = store().lock().unwrap();
    let mut bridges = st.settings["customBridges"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let Some(bridge) = bridges.iter_mut().find(|b| b["id"] == id) else {
        return Err("Мост не найден.".into());
    };
    bridge["enabled"] = json!(enabled);
    bridge["updatedAt"] = json!(now_ms());
    let clone = bridge.clone();
    st.settings["customBridges"] = Value::Array(bridges);
    sync_bridge_provider_locked(&mut st, &clone)?;
    save_settings_locked(&st);
    Ok(public_settings_from(&st))
}

pub fn get_custom_bridge(id: &str) -> Option<Value> {
    let st = store().lock().unwrap();
    st.settings["customBridges"].as_array().and_then(|arr| {
        arr.iter()
            .find(|b| b["id"] == id && b["enabled"].as_bool().unwrap_or(true))
            .cloned()
    })
}

// ---------------------------------------------------------------------------
// MCP config

pub fn save_mcp_server(input: &Value) -> Result<Value, String> {
    let mut st = store().lock().unwrap();
    if !input.is_object() {
        return Err("Некорректные данные MCP-сервера.".into());
    }
    let name = truncate_chars(
        &collapse_ws(obj_get(input, "name").as_str().unwrap_or("")),
        60,
    );
    if name.is_empty() {
        return Err("Укажите название сервера.".into());
    }
    let transport = obj_get(input, "transport").as_str().unwrap_or("");
    if transport != "stdio" && transport != "http" {
        return Err("Неизвестный тип транспорта MCP.".into());
    }
    let command = truncate_chars(
        obj_get(input, "command").as_str().unwrap_or("").trim(),
        2000,
    );
    let url = truncate_chars(
        obj_get(input, "url")
            .as_str()
            .unwrap_or("")
            .trim()
            .trim_end_matches('/'),
        2000,
    );
    if transport == "stdio" && command.is_empty() {
        return Err("Укажите команду запуска MCP-сервера.".into());
    }
    if transport == "http" {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err("URL MCP-сервера должен начинаться с http:// или https://.".into());
        }
        reqwest::Url::parse(&url).map_err(|_| "URL MCP-сервера указан неверно.".to_string())?;
    }
    let now = now_ms();
    let input_id = obj_get(input, "id").as_str().unwrap_or("");
    let valid_id = (4..=80).contains(&input_id.len())
        && input_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let mut servers = st.settings["mcpServers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let idx = if valid_id {
        servers.iter().position(|s| s["id"] == input_id)
    } else {
        None
    };
    let id = if let Some(i) = idx {
        servers[i]["id"].as_str().unwrap().to_string()
    } else if valid_id {
        input_id.to_string()
    } else {
        format!("mcp-{}", &new_id()[..8])
    };
    let existing = idx.map(|i| servers[i].clone());
    let mut server = json!({
        "id": id,
        "name": name,
        "transport": transport,
        "enabled": input.get("enabled").and_then(|v| v.as_bool()).or_else(|| existing.as_ref().and_then(|e| e.get("enabled")).and_then(|v| v.as_bool())).unwrap_or(true),
        "createdAt": existing.as_ref().and_then(|e| e.get("createdAt")).and_then(|v| v.as_i64()).unwrap_or(now),
        "updatedAt": now,
    });
    if transport == "stdio" {
        server["command"] = json!(command);
    } else {
        server["url"] = json!(url);
    }
    if let Some(i) = idx {
        servers[i] = server;
    } else {
        if servers.len() >= 24 {
            return Err("Достигнут лимит MCP-серверов (24).".into());
        }
        servers.push(server);
    }
    st.settings["mcpServers"] = Value::Array(servers);
    save_settings_locked(&st);
    Ok(public_settings_from(&st))
}

pub fn delete_mcp_server(id: &str) -> Value {
    let mut st = store().lock().unwrap();
    let arr: Vec<Value> = st.settings["mcpServers"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s["id"] != id)
        .collect();
    st.settings["mcpServers"] = Value::Array(arr);
    save_settings_locked(&st);
    public_settings_from(&st)
}

pub fn toggle_mcp_server(id: &str, enabled: bool) -> Result<Value, String> {
    let mut st = store().lock().unwrap();
    let mut servers = st.settings["mcpServers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let srv = servers
        .iter_mut()
        .find(|s| s["id"] == id)
        .ok_or("MCP-сервер не найден.")?;
    srv["enabled"] = json!(enabled);
    srv["updatedAt"] = json!(now_ms());
    st.settings["mcpServers"] = Value::Array(servers);
    save_settings_locked(&st);
    Ok(public_settings_from(&st))
}

// ---------------------------------------------------------------------------
// OpenCode bridge overrides

pub fn get_bridge_override() -> (Option<String>, Option<String>) {
    let st = store().lock().unwrap();
    let url = st.settings["bridgeUrl"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let pw = decrypt_key(
        st.settings
            .get("bridgePasswordEnc")
            .and_then(|v| v.as_str()),
    );
    (if url.is_empty() { None } else { Some(url) }, pw)
}

pub fn save_bridge_config(input: &Value) -> Result<Value, String> {
    let mut st = store().lock().unwrap();
    if !input.is_object() {
        return Err("Некорректные параметры моста.".into());
    }
    if let Some(auto) = input.get("autoConnect").and_then(|v| v.as_bool()) {
        st.settings["bridgeAutoConnect"] = json!(auto);
    }
    let mut url_origin_changed = false;
    if let Some(url_raw) = input.get("url").and_then(|v| v.as_str()) {
        let url = url_raw.trim().trim_end_matches('/').to_string();
        if !url.is_empty() {
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(
                    "Адрес сервиса OpenCode должен начинаться с http:// или https://.".into(),
                );
            }
            reqwest::Url::parse(&url)
                .map_err(|_| "Адрес сервиса OpenCode указан неверно.".to_string())?;
            crate::util::validate_api_base_url(&url)?;
        }
        let old_url = st.settings["bridgeUrl"]
            .as_str()
            .unwrap_or("")
            .trim()
            .trim_end_matches('/')
            .to_string();
        if !url.is_empty()
            && old_url != url
            && (old_url.is_empty() || !crate::util::same_origin(&old_url, &url))
        {
            url_origin_changed = true;
        }
        st.settings["bridgeUrl"] = json!(url);
    }
    let mut password_handled = false;
    if input.get("clearPassword").and_then(|v| v.as_bool()) == Some(true) {
        if let Some(obj) = st.settings.as_object_mut() {
            obj.remove("bridgePasswordEnc");
        }
        password_handled = true;
    }
    if let Some(pw) = input.get("password").and_then(|v| v.as_str()) {
        if !pw.trim().is_empty() {
            st.settings["bridgePasswordEnc"] = json!(encrypt_key(pw.trim()));
            password_handled = true;
        }
    }
    // A password stored for one service must not be sent to a different origin.
    if !password_handled && url_origin_changed {
        if let Some(obj) = st.settings.as_object_mut() {
            obj.remove("bridgePasswordEnc");
        }
    }
    save_settings_locked(&st);
    Ok(public_settings_from(&st))
}

// ---------------------------------------------------------------------------
// Sessions

pub fn valid_session_id(id: &str) -> bool {
    (6..=80).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn session_file_path(id: &str) -> Option<PathBuf> {
    if !valid_session_id(id) {
        return None;
    }
    Some(sessions_dir().join(format!("{id}.json")))
}

fn normalize_stale_session(session: &mut Value) -> bool {
    let mut changed = false;
    if let Some(msgs) = session.get_mut("messages").and_then(|v| v.as_array_mut()) {
        for m in msgs.iter_mut() {
            let role = m
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if role == "assistant" && m.get("status").and_then(|v| v.as_str()) == Some("streaming")
            {
                let has = !m
                    .get("content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .is_empty()
                    || m.get("toolCalls")
                        .and_then(|v| v.as_array())
                        .map(|a| !a.is_empty())
                        .unwrap_or(false);
                m["status"] = json!("error");
                m["error"] = json!(if has {
                    "Ответ был прерван."
                } else {
                    "Сессия была прервана до ответа модели."
                });
                changed = true;
            }
            if role == "tool" {
                let st = m.get("toolStatus").and_then(|v| v.as_str()).unwrap_or("");
                if st == "running" || st == "pending" || st == "awaiting-approval" {
                    m["toolStatus"] = json!("error");
                    if m.get("result")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .is_empty()
                    {
                        m["result"] = json!("Выполнение инструмента было прервано.");
                    }
                    changed = true;
                }
            }
        }
    }
    changed
}

pub fn load_session(id: &str, active: bool) -> Option<Value> {
    let file = session_file_path(id)?;
    if !file.exists() {
        return None;
    }
    let text = fs::read_to_string(&file).ok()?;
    let mut session: Value = serde_json::from_str(&text).ok()?;
    if !session.is_object()
        || !session
            .get("messages")
            .map(|v| v.is_array())
            .unwrap_or(false)
    {
        return None;
    }
    if session
        .get("changes")
        .map(|v| !v.is_array())
        .unwrap_or(true)
    {
        session["changes"] = json!([]);
    }
    if session
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .is_empty()
    {
        session["title"] = json!("Новая сессия");
    }
    if session
        .get("createdAt")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        == 0
    {
        session["createdAt"] = json!(now_ms());
    }
    if session
        .get("updatedAt")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        == 0
    {
        session["updatedAt"] = session["createdAt"].clone();
    }
    if !active && normalize_stale_session(&mut session) {
        save_session(&mut session);
    }
    Some(session)
}

pub fn save_session(session: &mut Value) {
    let id = session
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let Some(file) = session_file_path(&id) else {
        return;
    };
    session["updatedAt"] = json!(now_ms());
    let _ = write_json_atomic(&file, session);
}

pub fn summary_of(session: &Value) -> Value {
    let msgs = session
        .get("messages")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let msg_count = msgs
        .iter()
        .filter(|m| m.get("role").and_then(|v| v.as_str()) != Some("tool"))
        .count();
    let changes = session
        .get("changes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let change_count = changes
        .iter()
        .filter(|c| c.get("reverted").and_then(|v| v.as_bool()) != Some(true))
        .count();
    let total_tokens: i64 = msgs
        .iter()
        .filter(|m| m.get("role").and_then(|v| v.as_str()) == Some("assistant"))
        .map(|m| {
            m.get("usage")
                .and_then(|u| u.get("totalTokens"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
        })
        .sum();
    let mut out = json!({
        "id": session["id"],
        "title": session["title"],
        "workspace": session["workspace"],
        "createdAt": session["createdAt"],
        "updatedAt": session["updatedAt"],
        "mode": session.get("mode").and_then(|v| v.as_str()).unwrap_or("build"),
        "messageCount": msg_count,
        "changeCount": change_count,
        "totalTokens": total_tokens,
    });
    if let Some(pid) = session.get("providerId").and_then(|v| v.as_str()) {
        out["providerId"] = json!(pid);
    }
    if let Some(mid) = session.get("modelId").and_then(|v| v.as_str()) {
        out["modelId"] = json!(mid);
    }
    out
}

pub fn list_sessions() -> Vec<Value> {
    let dir = sessions_dir();
    let mut result: Vec<Value> = Vec::new();
    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&p) {
                if let Ok(session) = serde_json::from_str::<Value>(&text) {
                    if session.get("id").and_then(|v| v.as_str()).is_some()
                        && session
                            .get("messages")
                            .map(|v| v.is_array())
                            .unwrap_or(false)
                    {
                        result.push(summary_of(&session));
                    }
                }
            }
        }
    }
    result.sort_by(|a, b| {
        b["updatedAt"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&a["updatedAt"].as_i64().unwrap_or(0))
    });
    result
}

pub fn delete_session(id: &str) {
    if let Some(file) = session_file_path(id) {
        if file.exists() {
            let _ = fs::remove_file(file);
        }
    }
}

pub fn delete_all_sessions() {
    if let Ok(rd) = fs::read_dir(sessions_dir()) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("json") {
                let _ = fs::remove_file(p);
            }
        }
    }
}

pub fn rename_session(id: &str, title: &str) -> Result<(), String> {
    let Some(file) = session_file_path(id) else {
        return Err("Некорректный идентификатор сессии.".into());
    };
    if !file.exists() {
        return Err("Сессия не найдена.".into());
    }
    let text = fs::read_to_string(&file).map_err(|e| e.to_string())?;
    let mut session: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let clean: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = truncate_chars(&clean, 80);
    session["title"] = json!(if clean.is_empty() {
        "Новая сессия".to_string()
    } else {
        clean
    });
    // Keep updatedAt unchanged so renaming does not reorder the session list.
    let _ = write_json_atomic(&file, &session);
    Ok(())
}

pub fn create_title_from_text(text: &str) -> String {
    let mut clean = String::new();
    let mut in_code = false;
    let mut buf = String::new();
    for line in text.lines() {
        buf.push_str(line);
        buf.push('\n');
    }
    // Remove fenced code blocks.
    let mut rest = buf.as_str();
    while let Some(start) = rest.find("```") {
        clean.push_str(&rest[..start]);
        let after = &rest[start + 3..];
        if let Some(end) = after.find("```") {
            rest = &after[end + 3..];
        } else {
            rest = "";
            break;
        }
        in_code = true;
    }
    if !in_code {
        clean.push_str(&buf);
    } else {
        clean.push_str(rest);
    }
    let cleaned: String = clean
        .chars()
        .map(|c| if "#*_`>[]()".contains(c) { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        return "Новая сессия".to_string();
    }
    if cleaned.chars().count() > 52 {
        let mut cut: String = cleaned.chars().take(51).collect();
        cut = cut.trim_end().to_string();
        format!("{cut}…")
    } else {
        cleaned
    }
}

pub fn count_line_stats(before: Option<&str>, after: &str) -> (i64, i64) {
    match before {
        None => (
            if after.is_empty() {
                0
            } else {
                after.lines().count() as i64
            },
            0,
        ),
        Some(b) => {
            if b == after {
                return (0, 0);
            }
            let a_lines: Vec<&str> = b.split('\n').map(|l| l.trim_end_matches('\r')).collect();
            let b_lines: Vec<&str> = after
                .split('\n')
                .map(|l| l.trim_end_matches('\r'))
                .collect();
            if a_lines.len() * b_lines.len() > 2_000_000 {
                let mut counts: std::collections::HashMap<&str, i64> =
                    std::collections::HashMap::new();
                for l in &a_lines {
                    *counts.entry(l).or_insert(0) += 1;
                }
                let mut added = 0;
                for l in &b_lines {
                    let c = *counts.get(l).unwrap_or(&0);
                    if c > 0 {
                        counts.insert(l, c - 1);
                    } else {
                        added += 1;
                    }
                }
                let removed: i64 = counts.values().sum();
                return (added, removed);
            }
            let n = a_lines.len();
            let m = b_lines.len();
            let mut prev = vec![0u32; m + 1];
            let mut curr = vec![0u32; m + 1];
            for i in 1..=n {
                for j in 1..=m {
                    curr[j] = if a_lines[i - 1] == b_lines[j - 1] {
                        prev[j - 1] + 1
                    } else {
                        prev[j].max(curr[j - 1])
                    };
                }
                std::mem::swap(&mut prev, &mut curr);
                curr.iter_mut().for_each(|x| *x = 0);
            }
            let lcs = prev[m] as i64;
            (m as i64 - lcs, n as i64 - lcs)
        }
    }
}

pub fn fallback_workspace() -> String {
    let st = store().lock().unwrap();
    if let Some(lw) = st.settings.get("lastWorkspace").and_then(|v| v.as_str()) {
        if valid_dir(lw) {
            return lw.to_string();
        }
    }
    drop(st);
    if let Ok(env_ws) = std::env::var("THETA_WORKSPACE") {
        if valid_dir(env_ws.trim()) {
            return env_ws.trim().to_string();
        }
    }
    home_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_session_ids() {
        assert!(valid_session_id("abc12345"));
        assert!(valid_session_id("session-with-dashes_1"));
        assert!(!valid_session_id("short"));
        assert!(!valid_session_id("../escape"));
        assert!(!valid_session_id("bad id with spaces"));
    }

    #[test]
    fn normalizes_mcp_servers() {
        let stdio = normalize_mcp_server(
            &json!({ "name": "Local", "transport": "stdio", "command": "node server.js" }),
        );
        assert!(stdio.is_some());
        assert_eq!(stdio.unwrap()["transport"], "stdio");
        let bad = normalize_mcp_server(
            &json!({ "name": "Bad", "transport": "http", "url": "ftp://example.com" }),
        );
        assert!(bad.is_none());
        let missing = normalize_mcp_server(
            &json!({ "name": "Missing", "transport": "stdio", "command": "" }),
        );
        assert!(missing.is_none());
    }

    #[test]
    fn encrypts_and_decrypts_keys() {
        let enc = encrypt_key("sk-test-secret-12345");
        assert!(enc.starts_with("enc:") || enc.starts_with("enc2:") || enc.starts_with("b64:"));
        assert_eq!(
            decrypt_key(Some(&enc)).as_deref(),
            Some("sk-test-secret-12345")
        );
        assert_eq!(decrypt_key(None), None);
    }

    #[test]
    fn normalizes_projects_safely() {
        let out = normalize_projects(&json!([
            { "path": "  C:/work/app  ", "name": "  My   App ", "color": "#FF8800", "icon": "data:image/png;base64,AAAA" },
            { "path": "C:/work/app", "name": "duplicate" },
            { "path": "", "name": "empty path" },
            { "path": "C:/work/bad", "name": "Bad icon", "color": "red", "icon": "javascript:alert(1)" }
        ]));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["path"], "C:/work/app");
        assert_eq!(out[0]["name"], "My App");
        assert_eq!(out[0]["color"], "#ff8800");
        assert!(out[0]["icon"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png"));
        assert_eq!(out[1]["color"], "");
        assert_eq!(out[1]["icon"], "");
    }
}
