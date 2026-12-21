use crate::store;
use crate::util::now_ms;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const PROTOCOL_VERSION: &str = "2024-11-05";
const CACHE_TTL_MS: i64 = 60_000;
const ERROR_TTL_MS: i64 = 20_000;
const EXCHANGE_TIMEOUT_MS: u64 = 20_000;
const MAX_LINE_BYTES: usize = 4_000_000;

#[derive(Clone)]
struct CachedEntry {
    key: String,
    tools: Vec<Value>,
    fetched_at: i64,
    error: Option<String>,
    failed_at: Option<i64>,
}

#[derive(Default)]
struct McpCache {
    servers: HashMap<String, CachedEntry>,
    exposed: HashMap<String, (Value, String)>,
}

fn cache() -> &'static Mutex<McpCache> {
    static CACHE: OnceLock<Mutex<McpCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(McpCache::default()))
}

fn short_hash(s: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    format!("{:08x}", h.finish() as u32)
}

fn sanitize_tool_part(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "tool".to_string()
    } else {
        trimmed
    }
}

fn exposed_name_for(server_id: &str, tool_name: &str) -> String {
    let sid: String = sanitize_tool_part(server_id).chars().take(16).collect();
    let prefix = format!("mcp__{sid}__");
    let clean = sanitize_tool_part(tool_name);
    if prefix.len() + clean.len() <= 64 {
        return format!("{prefix}{clean}");
    }
    let hash = &short_hash(tool_name)[..6];
    let keep = 63usize.saturating_sub(prefix.len() + hash.len());
    let truncated: String = clean.chars().take(keep).collect();
    format!("{prefix}{truncated}_{hash}")
}

// ---------------------------------------------------------------------------
// Transports

#[cfg(windows)]
fn spawn_shell_command(command: &str) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("cmd.exe");
    c.creation_flags(0x08000000);
    c.raw_arg(format!("/D /S /C {command}"));
    c
}

#[cfg(not(windows))]
fn spawn_shell_command(command: &str) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("sh");
    c.args(["-c", command]);
    c
}

async fn next_line<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    timeout_ms: u64,
    stage: &str,
) -> Result<String, String> {
    let fut = async {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err(format!("MCP-процесс закрыл вывод во время {stage}."));
        }
        if line.len() > MAX_LINE_BYTES {
            return Err("MCP-сервер вернул слишком длинную строку.".to_string());
        }
        Ok(line)
    };
    tokio::time::timeout(Duration::from_millis(timeout_ms), fut)
        .await
        .map_err(|_| {
            format!(
                "MCP-сервер не ответил за {} с ({stage}).",
                timeout_ms / 1000
            )
        })?
}

async fn read_response<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    want_id: i64,
    timeout_ms: u64,
    stage: &str,
) -> Result<Value, String> {
    loop {
        let line = next_line(reader, timeout_ms, stage).await?;
        let t = line.trim();
        if !t.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(t) else {
            continue;
        };
        if v.get("id").and_then(|x| x.as_i64()) == Some(want_id) {
            if let Some(err) = v.get("error") {
                let message = err
                    .get("message")
                    .and_then(|x| x.as_str())
                    .unwrap_or("неизвестно");
                return Err(format!("Ошибка MCP: {message}"));
            }
            return Ok(v);
        }
    }
}

async fn kill_mcp_child(child: &mut tokio::process::Child, pid: u32) {
    if pid != 0 && child.try_wait().ok().flatten().is_none() {
        #[cfg(windows)]
        {
            let _ = tokio::process::Command::new("taskkill")
                .args(["/pid", &pid.to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
        let _ = child.kill().await;
    }
    let _ = child.wait().await;
}

async fn stdio_exchange(
    command: &str,
    extra_method: &str,
    extra_params: Value,
    timeout_ms: u64,
) -> Result<(Value, Value), String> {
    let mut child = spawn_shell_command(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Не удалось запустить MCP-процесс: {e}"))?;
    let pid = child.id().unwrap_or(0);
    let mut stdin = child.stdin.take().ok_or("Нет stdin у MCP-процесса.")?;
    let stdout = child.stdout.take().ok_or("Нет stdout у MCP-процесса.")?;

    let result: Result<(Value, Value), String> = async {
        let mut reader = BufReader::new(stdout);
        let init_req = json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "Theta", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        stdin
            .write_all(format!("{}\n", init_req).as_bytes())
            .await
            .map_err(|e| format!("Не удалось записать в MCP-процесс: {e}"))?;
        stdin.flush().await.ok();
        let init = read_response(&mut reader, 1, timeout_ms.min(12_000), "initialize").await?;
        let init_result = init.get("result").cloned().unwrap_or(Value::Null);

        let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        let _ = stdin.write_all(format!("{}\n", notif).as_bytes()).await;
        let _ = stdin.flush().await;
        let req = json!({
            "jsonrpc": "2.0", "id": 2, "method": extra_method, "params": extra_params
        });
        stdin
            .write_all(format!("{}\n", req).as_bytes())
            .await
            .map_err(|e| format!("Не удалось записать запрос в MCP-процесс: {e}"))?;
        stdin.flush().await.ok();
        let resp = read_response(&mut reader, 2, timeout_ms, extra_method).await?;
        Ok((
            init_result,
            resp.get("result").cloned().unwrap_or(Value::Null),
        ))
    }
    .await;

    let _ = stdin.shutdown().await;
    drop(stdin);
    kill_mcp_child(&mut child, pid).await;
    result
}

fn parse_sse_message(raw: &str, want_id: i64) -> Option<Value> {
    let normalized = raw.replace("\r\n", "\n");
    for block in normalized.split("\n\n") {
        let data: String = block
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .map(|l| l.trim())
            .collect::<Vec<_>>()
            .join("\n");
        if data.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(&data) {
            if v.get("id").and_then(|x| x.as_i64()) == Some(want_id) {
                return Some(v);
            }
        }
    }
    None
}

async fn http_rpc(
    client: &reqwest::Client,
    url: &str,
    session_id: &mut String,
    payload: &Value,
) -> Result<Value, String> {
    let mut req = client
        .post(url)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json");
    if !session_id.is_empty() {
        req = req.header("Mcp-Session-Id", session_id.as_str());
    }
    let res = req
        .json(payload)
        .send()
        .await
        .map_err(|e| format!("MCP-сервер недоступен: {e}"))?;
    if let Some(sid) = res
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
    {
        *session_id = sid.to_string();
    }
    let status = res.status();
    let ct = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let raw = res.text().await.unwrap_or_default();
    if payload.get("id").is_none() {
        return Ok(Value::Null);
    }
    if !status.is_success() {
        return Err(format!(
            "MCP-сервер ответил HTTP {}: {}",
            status.as_u16(),
            raw.chars().take(300).collect::<String>()
        ));
    }
    let want_id = payload.get("id").and_then(|v| v.as_i64()).unwrap_or(1);
    let msg = if ct.contains("text/event-stream") {
        parse_sse_message(&raw, want_id)
    } else {
        match serde_json::from_str::<Value>(&raw) {
            Ok(v) if v.is_array() => v.as_array().and_then(|a| {
                a.iter()
                    .find(|m| m.get("id").and_then(|x| x.as_i64()) == Some(want_id))
                    .cloned()
            }),
            Ok(v) => Some(v),
            Err(_) => None,
        }
    }
    .ok_or_else(|| "MCP-сервер вернул неожиданный ответ.".to_string())?;
    if let Some(err) = msg.get("error") {
        return Err(format!(
            "Ошибка MCP: {}",
            err.get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("неизвестно")
        ));
    }
    Ok(msg.get("result").cloned().unwrap_or(Value::Null))
}

async fn http_exchange(
    url: &str,
    extra_method: &str,
    extra_params: Value,
    timeout_ms: u64,
) -> Result<(Value, Value), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .build()
        .map_err(|e| e.to_string())?;
    let mut session_id = String::new();
    let init_req = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "Theta", "version": env!("CARGO_PKG_VERSION") }
        }
    });
    let init_result = http_rpc(&client, url, &mut session_id, &init_req).await?;
    let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let _ = http_rpc(&client, url, &mut session_id, &notif).await;
    let req = json!({
        "jsonrpc": "2.0", "id": 2, "method": extra_method, "params": extra_params
    });
    let result = http_rpc(&client, url, &mut session_id, &req).await?;
    Ok((init_result, result))
}

// ---------------------------------------------------------------------------
// Tool discovery & cache

fn parse_tools(result: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let Some(arr) = result.get("tools").and_then(|v| v.as_array()) else {
        return out;
    };
    for t in arr {
        let name = t.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        let mut schema = t.get("inputSchema").cloned().unwrap_or(Value::Null);
        if !schema.is_object() {
            schema = json!({ "type": "object", "properties": {} });
        }
        out.push(json!({
            "name": name,
            "description": t.get("description").and_then(|v| v.as_str()).unwrap_or(""),
            "inputSchema": schema,
        }));
    }
    out
}

fn server_transport(server: &Value) -> Result<(&'static str, String, String), String> {
    let transport = server
        .get("transport")
        .and_then(|v| v.as_str())
        .unwrap_or("stdio");
    let command = server
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let url = server
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if transport == "stdio" {
        if command.is_empty() {
            return Err("Не указана команда MCP-сервера.".into());
        }
        Ok(("stdio", command, url))
    } else if transport == "http" {
        if url.is_empty() {
            return Err("Не указан URL MCP-сервера.".into());
        }
        Ok(("http", command, url))
    } else {
        Err("Неизвестный транспорт MCP.".into())
    }
}

async fn exchange_for(
    transport: &str,
    command: &str,
    url: &str,
    method: &str,
    params: Value,
    timeout_ms: u64,
) -> Result<(Value, Value), String> {
    if transport == "stdio" {
        stdio_exchange(command, method, params, timeout_ms).await
    } else {
        http_exchange(url, method, params, timeout_ms).await
    }
}

pub async fn probe_server_value(server: &Value) -> Value {
    let started = now_ms();
    let parsed = server_transport(server);
    let result = match parsed {
        Ok((transport, command, url)) => {
            exchange_for(
                transport,
                &command,
                &url,
                "tools/list",
                json!({}),
                EXCHANGE_TIMEOUT_MS,
            )
            .await
        }
        Err(e) => Err(e),
    };
    match result {
        Ok((init, list)) => {
            let tools = parse_tools(&list);
            let server_name = init
                .pointer("/serverInfo/name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let server_version = init
                .pointer("/serverInfo/version")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let mut out = json!({
                "ok": true,
                "tools": tools,
                "durationMs": now_ms() - started,
            });
            if !server_name.is_empty() {
                out["serverName"] = json!(server_name);
            }
            if !server_version.is_empty() {
                out["serverVersion"] = json!(server_version);
            }
            out
        }
        Err(e) => json!({
            "ok": false,
            "tools": [],
            "error": e,
            "durationMs": now_ms() - started,
        }),
    }
}

fn server_key(transport: &str, command: &str, url: &str) -> String {
    format!("{transport}|{command}|{url}")
}

fn enabled_servers() -> Vec<Value> {
    let settings = store::get_public_settings();
    settings
        .get("mcpServers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true))
        .collect()
}

pub async fn get_mcp_tool_defs() -> Vec<Value> {
    let servers = enabled_servers();
    let now = now_ms();
    let mut need_fetch: Vec<(String, Value, String, &'static str, String, String)> = Vec::new();
    {
        let c = match cache().lock() {
            Ok(g) => g,
            Err(_) => return Vec::new(),
        };
        for srv in &servers {
            let Ok((transport, command, url)) = server_transport(srv) else {
                continue;
            };
            let id = srv
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let key = server_key(transport, &command, &url);
            let fresh = c.servers.get(&id).map(|entry| {
                if entry.key != key {
                    return false;
                }
                match (&entry.error, entry.failed_at) {
                    (Some(_), Some(failed_at)) => now - failed_at < ERROR_TTL_MS,
                    (Some(_), None) => false,
                    (None, _) => now - entry.fetched_at < CACHE_TTL_MS,
                }
            });
            if fresh != Some(true) {
                need_fetch.push((id, srv.clone(), key, transport, command, url));
            }
        }
    }

    if !need_fetch.is_empty() {
        let futures =
            need_fetch
                .into_iter()
                .map(|(id, srv, key, transport, command, url)| async move {
                    let res = exchange_for(
                        transport,
                        &command,
                        &url,
                        "tools/list",
                        json!({}),
                        EXCHANGE_TIMEOUT_MS,
                    )
                    .await
                    .map(|(_, list)| parse_tools(&list));
                    (id, srv, key, res)
                });
        let results = futures_util::future::join_all(futures).await;
        let mut c = match cache().lock() {
            Ok(g) => g,
            Err(_) => return Vec::new(),
        };
        let finished = now_ms();
        for (id, _srv, key, res) in results {
            match res {
                Ok(tools) => {
                    c.servers.insert(
                        id,
                        CachedEntry {
                            key,
                            tools,
                            fetched_at: finished,
                            error: None,
                            failed_at: None,
                        },
                    );
                }
                Err(e) => {
                    c.servers.insert(
                        id,
                        CachedEntry {
                            key,
                            tools: Vec::new(),
                            fetched_at: 0,
                            error: Some(e),
                            failed_at: Some(finished),
                        },
                    );
                }
            }
        }
    }

    let mut c = match cache().lock() {
        Ok(g) => g,
        Err(_) => return Vec::new(),
    };
    c.exposed.clear();
    let mut defs: Vec<Value> = Vec::new();
    for srv in &servers {
        let Ok((transport, command, url)) = server_transport(srv) else {
            continue;
        };
        let id = srv
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let key = server_key(transport, &command, &url);
        let Some(entry) = c.servers.get(&id).cloned() else {
            continue;
        };
        if entry.key != key || entry.error.is_some() {
            continue;
        }
        for tool in &entry.tools {
            let tool_name = tool.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if tool_name.is_empty() {
                continue;
            }
            let mut exposed = exposed_name_for(&id, tool_name);
            if c.exposed
                .get(&exposed)
                .map(|(existing, _)| {
                    existing.get("id").and_then(|v| v.as_str()) != Some(id.as_str())
                })
                .unwrap_or(false)
            {
                let suffix = &short_hash(&id)[..6];
                let keep = exposed.len().saturating_sub(suffix.len() + 1);
                exposed = format!(
                    "{}_{}",
                    exposed.chars().take(keep).collect::<String>(),
                    suffix
                );
            }
            let description = tool
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let params = tool
                .get("inputSchema")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            c.exposed
                .insert(exposed.clone(), (srv.clone(), tool_name.to_string()));
            defs.push(json!({
                "name": exposed,
                "description": description,
                "parameters": params,
            }));
        }
    }
    defs.sort_by(|a, b| {
        a["name"]
            .as_str()
            .unwrap_or("")
            .cmp(b["name"].as_str().unwrap_or(""))
    });
    defs
}

pub fn is_mcp_tool_name(name: &str) -> bool {
    name.starts_with("mcp__")
}

pub async fn call_mcp_exposed_tool(name: &str, args: &Value) -> (String, bool) {
    let found = cache()
        .lock()
        .ok()
        .and_then(|c| c.exposed.get(name).cloned());
    let Some((server, tool_name)) = found else {
        return (
            format!("MCP-инструмент {name} недоступен: сервер отключён или не найден."),
            true,
        );
    };
    let Ok((transport, command, url)) = server_transport(&server) else {
        return ("Некорректная конфигурация MCP-сервера.".to_string(), true);
    };
    let params = json!({ "name": tool_name, "arguments": args });
    match exchange_for(transport, &command, &url, "tools/call", params, 30_000).await {
        Ok((_, result)) => {
            let is_error = result
                .get("isError")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mut parts: Vec<String> = Vec::new();
            if let Some(arr) = result.get("content").and_then(|v| v.as_array()) {
                for item in arr {
                    match item.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                        "text" => {
                            if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                                parts.push(t.to_string());
                            }
                        }
                        "resource" => {
                            if let Some(t) = item.pointer("/resource/text").and_then(|v| v.as_str())
                            {
                                parts.push(t.to_string());
                            } else {
                                parts.push(item.to_string());
                            }
                        }
                        _ => parts.push(item.to_string()),
                    }
                }
            }
            let text = if parts.is_empty() {
                serde_json::to_string(&result).unwrap_or_default()
            } else {
                parts.join("\n")
            };
            let limited = if text.chars().count() > 30_000 {
                format!(
                    "{}\n… [вывод сокращён]",
                    text.chars().take(30_000).collect::<String>()
                )
            } else {
                text
            };
            (limited, is_error)
        }
        Err(e) => (format!("Ошибка MCP-инструмента {name}: {e}"), true),
    }
}

pub fn invalidate_mcp_cache(server_id: Option<&str>) {
    let Ok(mut c) = cache().lock() else {
        return;
    };
    match server_id {
        None => {
            c.servers.clear();
            c.exposed.clear();
        }
        Some(id) => {
            c.servers.remove(id);
            c.exposed
                .retain(|_, (srv, _)| srv.get("id").and_then(|v| v.as_str()) != Some(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_tool_and_server_parts() {
        assert_eq!(sanitize_tool_part("echo_text"), "echo_text");
        assert_eq!(sanitize_tool_part("my tool/name"), "my_tool_name");
        assert_eq!(sanitize_tool_part("///"), "tool");
    }

    #[test]
    fn exposed_names_are_prefixed_and_bounded() {
        let short = exposed_name_for("mcp-12345678", "echo_text");
        assert_eq!(short, "mcp__mcp-12345678__echo_text");
        let long = exposed_name_for(
            "server-with-a-very-long-identifier",
            "a-very-long-tool-name-that-keeps-going-and-going-forever",
        );
        assert!(long.starts_with("mcp__"));
        assert!(long.len() <= 64, "len={} name={}", long.len(), long);
    }

    #[test]
    fn parses_sse_json_rpc_response() {
        let raw = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"tools\":[]}}\n\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"ok\":true}}\n\n";
        let msg = parse_sse_message(raw, 2).expect("response id 2");
        assert_eq!(msg["result"]["ok"], true);
        assert!(parse_sse_message(raw, 3).is_none());
    }

    #[test]
    fn parses_tool_list_and_normalizes_schema() {
        let result = json!({
            "tools": [
                { "name": "echo_text", "description": "Echo", "inputSchema": { "type": "object", "properties": { "text": { "type": "string" } } } },
                { "name": "no_schema" },
                { "description": "missing name" }
            ]
        });
        let tools = parse_tools(&result);
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["name"], "echo_text");
        assert_eq!(
            tools[0]["inputSchema"]["properties"]["text"]["type"],
            "string"
        );
        assert_eq!(tools[1]["name"], "no_schema");
        assert_eq!(tools[1]["inputSchema"]["type"], "object");
    }
}
