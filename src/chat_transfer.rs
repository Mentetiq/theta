use crate::store;
use crate::util::{new_id, now_ms};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

fn title_to_file_slug(title: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for c in title.to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
        if out.chars().count() >= 40 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "theta-chat".into()
    } else {
        trimmed
    }
}

pub fn export_file_name(title: Option<&str>) -> String {
    match title {
        Some(t) => format!("theta-{}.json", title_to_file_slug(t)),
        None => "theta-chats.json".into(),
    }
}

pub fn build_chats_export(
    session_id: Option<&str>,
) -> Result<(String, usize, Option<String>), String> {
    let mut sessions: Vec<Value> = Vec::new();
    if let Some(id) = session_id {
        let session = store::load_session(id, true).ok_or("Сессия не найдена.")?;
        sessions.push(session);
    } else {
        for summary in store::list_sessions() {
            if let Some(id) = summary["id"].as_str() {
                if let Some(session) = store::load_session(id, true) {
                    sessions.push(session);
                }
            }
        }
    }
    let count = sessions.len();
    let title = if sessions.len() == 1 {
        sessions[0]["title"].as_str().map(|s| s.to_string())
    } else {
        None
    };
    let bundle = json!({
        "app": "Theta",
        "kind": "theta-sessions",
        "version": 1,
        "exportedAt": now_ms(),
        "sessions": sessions,
    });
    let text = serde_json::to_string_pretty(&bundle).map_err(|e| e.to_string())?;
    Ok((text, count, title))
}

fn as_string_array(value: Option<&Value>, max: usize) -> Option<Vec<String>> {
    let arr = value?.as_array()?;
    let out: Vec<String> = arr
        .iter()
        .filter_map(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .take(max)
        .map(|s| s.to_string())
        .collect();
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn sanitize_usage(raw: Option<&Value>) -> Option<Value> {
    let obj = raw?.as_object()?;
    let num = |k: &str| {
        obj.get(k)
            .and_then(|v| v.as_f64())
            .filter(|n| *n >= 0.0)
            .map(|n| n.round() as i64)
    };
    let input = num("inputTokens");
    let output = num("outputTokens");
    let total = num("totalTokens");
    if input.is_none() && output.is_none() && total.is_none() {
        return None;
    }
    let mut usage = json!({
        "inputTokens": input.unwrap_or(0),
        "outputTokens": output.unwrap_or(0),
        "totalTokens": total.unwrap_or(input.unwrap_or(0) + output.unwrap_or(0)),
    });
    if let Some(v) = num("reasoningTokens").filter(|v| *v > 0) {
        usage["reasoningTokens"] = json!(v);
    }
    if let Some(v) = num("cachedTokens").filter(|v| *v > 0) {
        usage["cachedTokens"] = json!(v);
    }
    if let Some(v) = num("cacheWriteTokens").filter(|v| *v > 0) {
        usage["cacheWriteTokens"] = json!(v);
    }
    if obj.get("estimated").and_then(|v| v.as_bool()) == Some(true) {
        usage["estimated"] = json!(true);
    }
    Some(usage)
}

fn sanitize_attachments(raw: Option<&Value>) -> Option<Vec<Value>> {
    let arr = raw?.as_array()?;
    let mut out = Vec::new();
    for item in arr.iter().take(12) {
        let path = item
            .get("path")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        // Imported chats may be untrusted: accept only plain workspace-relative paths.
        let Some(p) = path.and_then(|p| {
            let clean = p.replace('\\', "/");
            if clean == "."
                || clean.starts_with('/')
                || clean.contains(':')
                || clean
                    .split('/')
                    .any(|seg| seg.is_empty() || seg == "." || seg == "..")
            {
                None
            } else {
                Some(clean)
            }
        }) else {
            continue;
        };
        let mut att = json!({ "path": p });
        if let Some(sz) = item
            .get("size")
            .and_then(|v| v.as_f64())
            .filter(|s| *s >= 0.0)
        {
            att["size"] = json!(sz.round() as i64);
        }
        out.push(att);
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn normalize_messages(raw_messages: &[Value]) -> Vec<Value> {
    let mut msg_id_map: HashMap<String, String> = HashMap::new();
    let mut call_id_map: HashMap<String, String> = HashMap::new();
    let mut map_msg = |old: Option<&str>| -> String {
        if let Some(k) = old.filter(|s| !s.is_empty()) {
            if let Some(id) = msg_id_map.get(k) {
                return id.clone();
            }
            let id = new_id();
            msg_id_map.insert(k.to_string(), id.clone());
            id
        } else {
            new_id()
        }
    };
    // First pass: register message ids and tool call ids.
    for item in raw_messages {
        let _ = map_msg(item.get("id").and_then(|v| v.as_str()));
        if item.get("role").and_then(|v| v.as_str()) == Some("assistant") {
            if let Some(calls) = item.get("toolCalls").and_then(|v| v.as_array()) {
                for tc in calls {
                    if let Some(id) = tc
                        .get("id")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        call_id_map
                            .entry(id.to_string())
                            .or_insert_with(|| format!("imp_{}", &new_id()[..12]));
                    }
                }
            }
        }
    }
    let mut out: Vec<Value> = Vec::new();
    let mut last_time = 0i64;
    for item in raw_messages {
        let role = item.get("role").and_then(|v| v.as_str()).unwrap_or("");
        if !matches!(role, "user" | "assistant" | "tool") {
            continue;
        }
        let id = map_msg(item.get("id").and_then(|v| v.as_str()));
        let created = item
            .get("createdAt")
            .and_then(|v| v.as_i64())
            .filter(|t| *t > 0)
            .unwrap_or_else(|| (last_time + 1).max(now_ms()));
        last_time = created;
        let content = item
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if role == "user" {
            let mut m =
                json!({ "id": id, "role": "user", "content": content, "createdAt": created });
            if let Some(att) = sanitize_attachments(item.get("attachments")) {
                m["attachments"] = Value::Array(att);
            }
            if let Some(ids) = as_string_array(item.get("skillIds"), 16) {
                m["skillIds"] = json!(ids);
            }
            if let Some(names) = as_string_array(item.get("skillNames"), 16) {
                m["skillNames"] = json!(names);
            }
            out.push(m);
            continue;
        }
        if role == "assistant" {
            let mut tool_calls: Vec<Value> = Vec::new();
            if let Some(arr) = item.get("toolCalls").and_then(|v| v.as_array()) {
                for tc in arr {
                    let name = tc
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if name.is_empty() {
                        continue;
                    }
                    let cid = tc
                        .get("id")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .and_then(|old| call_id_map.get(old).cloned())
                        .unwrap_or_else(|| format!("imp_{}", &new_id()[..12]));
                    let arguments = match tc.get("arguments") {
                        Some(Value::String(s)) => s.clone(),
                        Some(other) => other.to_string(),
                        None => "{}".into(),
                    };
                    tool_calls.push(json!({ "id": cid, "name": name, "arguments": arguments }));
                }
            }
            let status = match item.get("status").and_then(|v| v.as_str()) {
                Some("error") => "error",
                Some("stopped") => "stopped",
                Some("streaming") => "done",
                _ => "done",
            };
            let mut m = json!({
                "id": id, "role": "assistant", "content": content, "createdAt": created, "status": status,
            });
            if let Some(r) = item
                .get("reasoning")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                m["reasoning"] = json!(r);
            }
            if !tool_calls.is_empty() {
                m["toolCalls"] = Value::Array(tool_calls.clone());
            }
            if let Some(v) = item
                .get("model")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                m["model"] = json!(v);
            }
            if let Some(v) = item
                .get("providerId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                m["providerId"] = json!(v);
            }
            if let Some(v) = item
                .get("error")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                m["error"] = json!(v);
            }
            if item.get("stopped").and_then(|v| v.as_bool()) == Some(true) {
                m["stopped"] = json!(true);
            }
            if let Some(u) = sanitize_usage(item.get("usage")) {
                m["usage"] = u;
            }
            if content.trim().is_empty()
                && m.get("reasoning").is_none()
                && tool_calls.is_empty()
                && status != "error"
            {
                continue;
            }
            out.push(m);
            continue;
        }
        // tool
        let raw_call = item
            .get("toolCallId")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let Some(call_id) = call_id_map.get(raw_call) else {
            continue;
        };
        let tool_status = item
            .get("toolStatus")
            .and_then(|v| v.as_str())
            .filter(|s| matches!(*s, "done" | "error" | "denied" | "stopped"))
            .unwrap_or("error");
        let approval = match item.get("approval").and_then(|v| v.as_str()) {
            Some(s @ ("auto" | "once" | "session" | "denied")) => json!(s),
            _ => Value::Null,
        };
        let mut m = json!({
            "id": id, "role": "tool", "content": "", "createdAt": created,
            "toolCallId": call_id, "result": item.get("result").and_then(|v| v.as_str()).unwrap_or_else(|| item.get("content").and_then(|v| v.as_str()).unwrap_or("")),
            "toolStatus": tool_status, "approval": approval,
        });
        if let Some(n) = item.get("name").and_then(|v| v.as_str()) {
            m["name"] = json!(n);
        }
        m["args"] = if item.get("args").map(|v| v.is_object()).unwrap_or(false) {
            item["args"].clone()
        } else {
            Value::Null
        };
        if let Some(r) = item.get("rawArgs").and_then(|v| v.as_str()) {
            m["rawArgs"] = json!(r);
        }
        if let Some(d) = item
            .get("durationMs")
            .and_then(|v| v.as_f64())
            .filter(|d| *d >= 0.0)
        {
            m["durationMs"] = json!(d.round() as i64);
        }
        out.push(m);
    }
    out
}

fn normalize_imported_session(
    raw: &Value,
    fallback_workspace: &str,
    now: i64,
) -> Result<Option<Value>, String> {
    if !raw.is_object() || raw.is_array() {
        return Err("Пропущена запись: это не объект чата.".into());
    }
    let messages_raw = if let Some(arr) = raw.get("messages").and_then(|v| v.as_array()) {
        arr.clone()
    } else if let Some(arr) = raw
        .get("chat")
        .and_then(|c| c.get("messages"))
        .and_then(|v| v.as_array())
    {
        arr.clone()
    } else {
        return Err("Пропущен чат без массива сообщений.".into());
    };
    let messages = normalize_messages(&messages_raw);
    if messages.is_empty() {
        return Err("Пропущен пустой чат (нет поддерживаемых сообщений).".into());
    }
    let first_user = messages.iter().find(|m| m["role"] == "user");
    let title_raw = raw
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    let title = if !title_raw.is_empty() {
        title_raw
    } else if let Some(u) = first_user {
        store::create_title_from_text(u["content"].as_str().unwrap_or(""))
    } else {
        "Импортированная сессия".into()
    };
    let title = title.chars().take(80).collect::<String>();
    // Never let an imported chat point the session at an arbitrary directory on disk;
    // open it in the current workspace instead.
    let workspace = fallback_workspace.to_string();
    let created_at = raw
        .get("createdAt")
        .and_then(|v| v.as_i64())
        .filter(|t| *t > 0)
        .unwrap_or(now);
    let updated_at = raw
        .get("updatedAt")
        .and_then(|v| v.as_i64())
        .filter(|t| *t > 0)
        .unwrap_or(created_at);
    let mode = if raw.get("mode").and_then(|v| v.as_str()) == Some("plan") {
        "plan"
    } else {
        "build"
    };
    let mut session = json!({
        "id": new_id(),
        "title": title,
        "workspace": workspace,
        "createdAt": created_at,
        "updatedAt": updated_at,
        "mode": mode,
        "messages": messages,
        "changes": [],
    });
    if let Some(pid) = raw
        .get("providerId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        session["providerId"] = json!(pid);
    }
    if let Some(mid) = raw
        .get("modelId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        session["modelId"] = json!(mid);
    }
    Ok(Some(session))
}

pub fn import_chats_from_json(raw_text: &str, fallback_workspace: &str) -> Result<Value, String> {
    let parsed: Value = serde_json::from_str(raw_text)
        .map_err(|_| "Файл не является корректным JSON.".to_string())?;
    if !parsed.is_object() && !parsed.is_array() {
        return Err("В файле нет данных чатов.".into());
    }
    let candidates: Vec<Value> = if let Some(arr) = parsed.as_array() {
        arr.clone()
    } else if let Some(arr) = parsed.get("sessions").and_then(|v| v.as_array()) {
        arr.clone()
    } else if let Some(arr) = parsed.get("chats").and_then(|v| v.as_array()) {
        arr.clone()
    } else if parsed
        .get("messages")
        .map(|v| v.is_array())
        .unwrap_or(false)
    {
        vec![parsed.clone()]
    } else if let Some(arr) = parsed.pointer("/data/sessions").and_then(|v| v.as_array()) {
        arr.clone()
    } else {
        vec![]
    };
    if candidates.is_empty() {
        return Err("В файле не найдено ни одного чата Theta (ожидается экспорт Theta или объект с полем messages).".into());
    }
    if candidates.len() > 200 {
        return Err("В одном файле слишком много чатов (максимум 200).".into());
    }
    let now = now_ms();
    let mut warnings: Vec<String> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    let mut titles: Vec<String> = Vec::new();
    for cand in &candidates {
        match normalize_imported_session(cand, fallback_workspace, now) {
            Ok(Some(mut session)) => {
                store::save_session(&mut session);
                if let Some(id) = session["id"].as_str() {
                    ids.push(id.to_string());
                }
                if let Some(t) = session["title"].as_str() {
                    titles.push(t.to_string());
                }
            }
            Ok(None) => {}
            Err(w) => warnings.push(w),
        }
    }
    if ids.is_empty() {
        return Err(warnings
            .first()
            .cloned()
            .unwrap_or_else(|| "В файле не оказалось чатов, которые можно импортировать.".into()));
    }
    let imported = ids.len();
    let message = format!(
        "Импортировано чатов: {}{}",
        imported,
        if warnings.is_empty() {
            String::new()
        } else {
            format!(" · пропущено записей: {}", warnings.len())
        }
    );
    Ok(json!({
        "imported": imported,
        "titles": titles,
        "ids": ids,
        "warnings": warnings,
        "message": message,
        "settings": store::get_public_settings(),
        "summaries": store::list_sessions(),
    }))
}

#[allow(dead_code)]
fn _unused(_: Map<String, Value>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_file_names_are_safe_slugs() {
        assert_eq!(export_file_name(None), "theta-chats.json");
        assert_eq!(
            export_file_name(Some("My Chat / Test")),
            "theta-my-chat-test.json"
        );
        assert_eq!(export_file_name(Some("   ")), "theta-theta-chat.json");
        let name = export_file_name(Some("../../etc/passwd"));
        assert!(!name.contains(".."));
        assert!(!name.contains('/'));
        assert!(!name.contains('\\'));
    }
}
