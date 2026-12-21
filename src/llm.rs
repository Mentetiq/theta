use crate::opencode_bridge::generate_via_opencode;
use crate::store;
use crate::util::{now_ms, truncate_chars};
use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use std::time::Duration;
use tokio::sync::watch;

#[derive(Clone, Debug)]
pub struct LlmMessage {
    pub role: String,
    pub content: String,
    pub tool_calls: Vec<ToolCallOut>,
    pub tool_call_id: Option<String>,
    pub name: Option<String>,
    pub is_error: bool,
}

#[derive(Clone, Debug)]
pub struct ToolCallOut {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug)]
pub struct LlmToolDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Clone, Debug, Default)]
pub struct UsageOut {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub reasoning_tokens: Option<i64>,
    pub cached_tokens: Option<i64>,
    pub cache_write_tokens: Option<i64>,
    pub estimated: bool,
}

impl UsageOut {
    pub fn to_value(&self) -> Value {
        let mut v = json!({
            "inputTokens": self.input_tokens,
            "outputTokens": self.output_tokens,
            "totalTokens": self.total_tokens,
        });
        if let Some(r) = self.reasoning_tokens {
            if r > 0 {
                v["reasoningTokens"] = json!(r);
            }
        }
        if let Some(c) = self.cached_tokens {
            if c > 0 {
                v["cachedTokens"] = json!(c);
            }
        }
        if let Some(c) = self.cache_write_tokens {
            if c > 0 {
                v["cacheWriteTokens"] = json!(c);
            }
        }
        if self.estimated {
            v["estimated"] = json!(true);
        }
        v
    }
}

#[derive(Clone, Debug)]
pub struct StreamResult {
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCallOut>,
    pub usage: UsageOut,
    // Kept for diagnostics/telemetry; the agent currently decides completion by tool_calls.
    #[allow(dead_code)]
    pub finish_reason: String,
}

pub fn estimate_tokens(text: &str) -> i64 {
    ((text.chars().count() as f64) / 3.0).ceil() as i64
}

fn env_trim(s: &str) -> String {
    s.trim().trim_end_matches('/').to_string()
}

fn client(timeout_secs: u64) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(25))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .unwrap_or_default()
}

fn api_error(status: u16, body: &str, secret: &str) -> String {
    let detail = if let Ok(json) = serde_json::from_str::<Value>(body) {
        let err = json.get("error");
        if let Some(s) = err.and_then(|e| e.as_str()) {
            s.to_string()
        } else if let Some(obj) = err.and_then(|e| e.as_object()) {
            obj.get("message")
                .or_else(|| obj.get("msg"))
                .or_else(|| obj.get("code"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        } else if let Some(m) = json.get("message").and_then(|v| v.as_str()) {
            m.to_string()
        } else {
            String::new()
        }
    } else {
        body.trim().chars().take(400).collect()
    };
    let detail = crate::util::redact_secrets(&detail, &[secret]);
    if detail.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {detail}")
    }
}

fn needs_responses_fallback(status: u16, body: &str) -> bool {
    if !(status == 400 || status == 404 || status == 405) {
        return false;
    }
    let lower = body.to_lowercase();
    lower.contains("chat_completions_disabled")
        || (lower.contains("/responses") && lower.contains("not"))
}

struct SseState {
    event: String,
    data: String,
    buf: String,
}

async fn read_sse(
    res: reqwest::Response,
    abort: &mut watch::Receiver<bool>,
    mut on_event: impl FnMut(&str, &Value) -> Result<(), String>,
) -> Result<(), String> {
    let mut stream = res.bytes_stream();
    let mut st = SseState {
        event: String::new(),
        data: String::new(),
        buf: String::new(),
    };
    let dispatch = |st: &mut SseState,
                    on_event: &mut dyn FnMut(&str, &Value) -> Result<(), String>|
     -> Result<(), String> {
        if st.data.is_empty() {
            return Ok(());
        }
        let data = std::mem::take(&mut st.data);
        let event = std::mem::take(&mut st.event);
        let trimmed = data.trim();
        if trimmed == "[DONE]" || trimmed.is_empty() {
            return Ok(());
        }
        match serde_json::from_str::<Value>(trimmed) {
            Ok(v) => on_event(&event, &v),
            Err(_) => Ok(()),
        }
    };
    loop {
        tokio::select! {
            _ = abort.changed() => return Err("__ABORTED__".into()),
            chunk = stream.next() => {
                match chunk {
                    Some(Ok(bytes)) => {
                        st.buf.push_str(&String::from_utf8_lossy(&bytes));
                        while let Some(pos) = st.buf.find('\n') {
                            let line = st.buf[..pos].trim_end_matches('\r').to_string();
                            st.buf.drain(..=pos);
                            if line.is_empty() {
                                dispatch(&mut st, &mut on_event)?;
                            } else if let Some(rest) = line.strip_prefix("event:") {
                                st.event = rest.trim().to_string();
                            } else if let Some(rest) = line.strip_prefix("data:") {
                                if !st.data.is_empty() { st.data.push('\n'); }
                                st.data.push_str(rest.trim_start());
                            }
                        }
                    }
                    Some(Err(e)) => return Err(format!("Поток ответа прервался: {e}")),
                    None => break,
                }
            }
        }
    }
    let _ = dispatch(&mut st, &mut on_event);
    Ok(())
}

fn apply_usage(
    out: &mut UsageOut,
    prompt: Option<i64>,
    completion: Option<i64>,
    total: Option<i64>,
    reasoning: Option<i64>,
    cached: Option<i64>,
    cache_write: Option<i64>,
) {
    if let Some(p) = prompt {
        out.input_tokens = p;
    }
    if let Some(c) = completion {
        out.output_tokens = c;
    }
    out.total_tokens = total.unwrap_or(out.input_tokens + out.output_tokens);
    if let Some(r) = reasoning {
        if r > 0 {
            out.reasoning_tokens = Some(r);
        }
    }
    if let Some(c) = cached {
        if c > 0 {
            out.cached_tokens = Some(c);
        }
    }
    if let Some(c) = cache_write {
        if c > 0 {
            out.cache_write_tokens = Some(c);
        }
    }
}

fn json_i64(v: Option<&Value>) -> Option<i64> {
    v.and_then(|x| x.as_i64())
        .or_else(|| v.and_then(|x| x.as_f64()).map(|f| f.round() as i64))
}

// ---------------------------------------------------------------------------
// OpenAI-compatible: Chat Completions

fn openai_chat_messages(messages: &[LlmMessage]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for m in messages {
        match m.role.as_str() {
            "system" => out.push(json!({ "role": "system", "content": m.content })),
            "user" => out.push(json!({ "role": "user", "content": m.content })),
            "assistant" => {
                let mut obj = Map::new();
                obj.insert("role".into(), json!("assistant"));
                if m.tool_calls.is_empty() {
                    obj.insert("content".into(), json!(m.content));
                } else {
                    obj.insert(
                        "content".into(),
                        if m.content.is_empty() {
                            Value::Null
                        } else {
                            json!(m.content)
                        },
                    );
                    let calls: Vec<Value> = m
                        .tool_calls
                        .iter()
                        .map(|tc| json!({ "id": tc.id, "type": "function", "function": { "name": tc.name, "arguments": tc.arguments } }))
                        .collect();
                    obj.insert("tool_calls".into(), Value::Array(calls));
                }
                out.push(Value::Object(obj));
            }
            "tool" => out.push(json!({
                "role": "tool",
                "tool_call_id": m.tool_call_id.clone().unwrap_or_default(),
                "content": m.content,
            })),
            _ => out.push(json!({ "role": "user", "content": m.content })),
        }
    }
    out
}

async fn stream_openai_chat(
    provider: &Value,
    model: &Value,
    messages: &[LlmMessage],
    tools: &[LlmToolDef],
    abort: &mut watch::Receiver<bool>,
    on_text: &mut (dyn FnMut(&str) + Send),
    on_reasoning: &mut (dyn FnMut(&str) + Send),
) -> Result<StreamResult, (String, u16, String)> {
    let base = env_trim(
        provider["baseUrl"]
            .as_str()
            .unwrap_or("https://api.openai.com/v1"),
    );
    let url = format!("{base}/chat/completions");
    let mut body = json!({
        "model": model["id"],
        "messages": openai_chat_messages(messages),
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(
            tools
                .iter()
                .map(|t| json!({ "type": "function", "function": { "name": t.name, "description": t.description, "parameters": t.parameters } }))
                .collect(),
        );
    }
    let api_key = provider["apiKey"].as_str().unwrap_or("");
    let mut req = client(300)
        .post(&url)
        .header("Accept", "text/event-stream")
        .json(&body);
    if !api_key.is_empty() {
        req = req.bearer_auth(api_key);
    }
    let res = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return Err((
                crate::util::redact_secrets(
                    &format!("Не удалось подключиться к провайдеру: {e}"),
                    &[api_key],
                ),
                0,
                String::new(),
            ))
        }
    };
    let status = res.status().as_u16();
    if status >= 400 {
        let text = res.text().await.unwrap_or_default();
        return Err((api_error(status, &text, api_key), status, text));
    }
    let ct = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut usage = UsageOut::default();
    let mut finish_reason = String::new();
    let mut calls: std::collections::BTreeMap<i64, (String, String, String)> =
        std::collections::BTreeMap::new();

    if !ct.contains("event-stream") {
        // Non-stream JSON response.
        let text = res.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text).map_err(|e| {
            (
                format!("Некорректный ответ провайдера: {e}"),
                status,
                text.clone(),
            )
        })?;
        if v.get("error").is_some() {
            return Err((api_error(status, &text, api_key), status, text));
        }
        if let Some(msg) = v["choices"][0]["message"].as_object() {
            if let Some(c) = msg.get("content").and_then(|x| x.as_str()) {
                content.push_str(c);
                on_text(c);
            }
            if let Some(r) = msg
                .get("reasoning_content")
                .or_else(|| msg.get("reasoning"))
                .and_then(|x| x.as_str())
            {
                reasoning.push_str(r);
                on_reasoning(r);
            }
            if let Some(tcs) = msg.get("tool_calls").and_then(|x| x.as_array()) {
                for (i, tc) in tcs.iter().enumerate() {
                    let id = tc
                        .get("id")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let name = tc
                        .pointer("/function/name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let args = tc
                        .pointer("/function/arguments")
                        .and_then(|x| x.as_str())
                        .unwrap_or("{}")
                        .to_string();
                    calls.insert(i as i64, (id, name, args));
                }
            }
        }
        if let Some(u) = v.get("usage") {
            apply_usage(
                &mut usage,
                json_i64(u.get("prompt_tokens")),
                json_i64(u.get("completion_tokens")),
                json_i64(u.get("total_tokens")),
                json_i64(u.pointer("/completion_tokens_details/reasoning_tokens")),
                json_i64(u.pointer("/prompt_tokens_details/cached_tokens")),
                None,
            );
        }
        finish_reason = v["choices"][0]["finish_reason"]
            .as_str()
            .unwrap_or("")
            .to_string();
    } else {
        let parse_res = read_sse(res, abort, |_ev, v| {
            if v.get("error").is_some() {
                let msg = v
                    .pointer("/error/message")
                    .and_then(|x| x.as_str())
                    .unwrap_or("Ошибка провайдера");
                return Err(msg.to_string());
            }
            if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
                apply_usage(
                    &mut usage,
                    json_i64(u.get("prompt_tokens")),
                    json_i64(u.get("completion_tokens")),
                    json_i64(u.get("total_tokens")),
                    json_i64(u.pointer("/completion_tokens_details/reasoning_tokens")),
                    json_i64(u.pointer("/prompt_tokens_details/cached_tokens")),
                    None,
                );
            }
            if let Some(choice) = v.get("choices").and_then(|c| c.get(0)) {
                if let Some(fr) = choice.get("finish_reason").and_then(|x| x.as_str()) {
                    finish_reason = fr.to_string();
                }
                if let Some(delta) = choice.get("delta") {
                    if let Some(c) = delta.get("content").and_then(|x| x.as_str()) {
                        if !c.is_empty() {
                            content.push_str(c);
                            on_text(c);
                        }
                    }
                    for key in ["reasoning_content", "reasoning"] {
                        if let Some(r) = delta.get(key).and_then(|x| x.as_str()) {
                            if !r.is_empty() {
                                reasoning.push_str(r);
                                on_reasoning(r);
                            }
                        }
                    }
                    if let Some(tcs) = delta.get("tool_calls").and_then(|x| x.as_array()) {
                        for tc in tcs {
                            let idx = tc.get("index").and_then(|x| x.as_i64()).unwrap_or(0);
                            let entry = calls
                                .entry(idx)
                                .or_insert_with(|| (String::new(), String::new(), String::new()));
                            if let Some(id) = tc.get("id").and_then(|x| x.as_str()) {
                                if !id.is_empty() {
                                    entry.0 = id.to_string();
                                }
                            }
                            if let Some(name) =
                                tc.pointer("/function/name").and_then(|x| x.as_str())
                            {
                                if !name.is_empty() {
                                    entry.1.push_str(name);
                                }
                            }
                            if let Some(args) =
                                tc.pointer("/function/arguments").and_then(|x| x.as_str())
                            {
                                entry.2.push_str(args);
                            }
                        }
                    }
                }
            }
            Ok(())
        })
        .await;
        if let Err(e) = parse_res {
            if e == "__ABORTED__" || *abort.borrow() {
                return Err(("__ABORTED__".into(), 0, String::new()));
            }
            return Err((
                crate::util::redact_secrets(&e, &[api_key]),
                status,
                String::new(),
            ));
        }
    }
    let tool_calls: Vec<ToolCallOut> = calls
        .into_values()
        .filter(|(_, name, _)| !name.trim().is_empty())
        .enumerate()
        .map(|(i, (id, name, args))| ToolCallOut {
            id: if id.is_empty() {
                format!("call_{}_{}", now_ms(), i)
            } else {
                id
            },
            name: name.trim().to_string(),
            arguments: if args.trim().is_empty() {
                "{}".into()
            } else {
                args
            },
        })
        .collect();
    Ok(StreamResult {
        content,
        reasoning,
        tool_calls,
        usage,
        finish_reason,
    })
}

// ---------------------------------------------------------------------------
// OpenAI-compatible: Responses API

fn responses_input(messages: &[LlmMessage]) -> (Option<String>, Vec<Value>) {
    let mut instructions: Vec<String> = Vec::new();
    let mut input: Vec<Value> = Vec::new();
    for m in messages {
        match m.role.as_str() {
            "system" => instructions.push(m.content.clone()),
            "user" => input.push(json!({ "role": "user", "content": m.content })),
            "assistant" => {
                if !m.content.trim().is_empty() {
                    input.push(json!({ "role": "assistant", "content": m.content }));
                }
                for tc in &m.tool_calls {
                    input.push(json!({ "type": "function_call", "call_id": tc.id, "name": tc.name, "arguments": tc.arguments }));
                }
            }
            "tool" => input.push(json!({
                "type": "function_call_output",
                "call_id": m.tool_call_id.clone().unwrap_or_default(),
                "output": m.content,
            })),
            _ => input.push(json!({ "role": "user", "content": m.content })),
        }
    }
    (
        if instructions.is_empty() {
            None
        } else {
            Some(instructions.join("\n\n"))
        },
        input,
    )
}

async fn stream_openai_responses(
    provider: &Value,
    model: &Value,
    messages: &[LlmMessage],
    tools: &[LlmToolDef],
    abort: &mut watch::Receiver<bool>,
    on_text: &mut (dyn FnMut(&str) + Send),
    on_reasoning: &mut (dyn FnMut(&str) + Send),
) -> Result<StreamResult, (String, u16, String)> {
    let base = env_trim(
        provider["baseUrl"]
            .as_str()
            .unwrap_or("https://api.openai.com/v1"),
    );
    let url = format!("{base}/responses");
    let (instructions, input) = responses_input(messages);
    let mut body = json!({ "model": model["id"], "input": input, "stream": true });
    if let Some(ins) = instructions {
        body["instructions"] = json!(ins);
    }
    if !tools.is_empty() {
        body["tools"] = Value::Array(
            tools
                .iter()
                .map(|t| json!({ "type": "function", "name": t.name, "description": t.description, "parameters": t.parameters }))
                .collect(),
        );
    }
    let api_key = provider["apiKey"].as_str().unwrap_or("");
    let mut req = client(300)
        .post(&url)
        .header("Accept", "text/event-stream")
        .json(&body);
    if !api_key.is_empty() {
        req = req.bearer_auth(api_key);
    }
    let res = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return Err((
                crate::util::redact_secrets(
                    &format!("Не удалось подключиться к провайдеру: {e}"),
                    &[api_key],
                ),
                0,
                String::new(),
            ))
        }
    };
    let status = res.status().as_u16();
    if status >= 400 {
        let text = res.text().await.unwrap_or_default();
        return Err((api_error(status, &text, api_key), status, text));
    }
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut usage = UsageOut::default();
    let mut finish_reason = String::new();
    let mut tool_calls: Vec<ToolCallOut> = Vec::new();

    let ct = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    if !ct.contains("event-stream") {
        let text = res.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text).map_err(|e| {
            (
                format!("Некорректный ответ провайдера: {e}"),
                status,
                text.clone(),
            )
        })?;
        if v.get("error").is_some() {
            return Err((api_error(status, &text, api_key), status, text));
        }
        collect_responses_output(&v, &mut content, &mut tool_calls, &mut usage);
        finish_reason = v
            .get("status")
            .and_then(|s| s.as_str())
            .unwrap_or("completed")
            .to_string();
        if !content.is_empty() {
            on_text(&content);
        }
    } else {
        let parse_res = read_sse(res, abort, |_ev, v| {
            let ty = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
            match ty {
                "response.output_text.delta" => {
                    if let Some(d) = v.get("delta").and_then(|x| x.as_str()) {
                        if !d.is_empty() {
                            content.push_str(d);
                            on_text(d);
                        }
                    }
                }
                "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                    if let Some(d) = v.get("delta").and_then(|x| x.as_str()) {
                        if !d.is_empty() {
                            reasoning.push_str(d);
                            on_reasoning(d);
                        }
                    }
                }
                "response.output_item.done" => {
                    if let Some(item) = v.get("item") {
                        if item.get("type").and_then(|x| x.as_str()) == Some("function_call") {
                            let id = item
                                .get("call_id")
                                .or_else(|| item.get("id"))
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            let name = item
                                .get("name")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            let args = item
                                .get("arguments")
                                .and_then(|x| x.as_str())
                                .unwrap_or("{}")
                                .to_string();
                            if !name.is_empty()
                                && !tool_calls.iter().any(|t| t.id == id && !id.is_empty())
                            {
                                tool_calls.push(ToolCallOut {
                                    id: if id.is_empty() {
                                        format!("call_{}", now_ms())
                                    } else {
                                        id
                                    },
                                    name,
                                    arguments: args,
                                });
                            }
                        }
                    }
                }
                "response.completed" | "response.incomplete" => {
                    if let Some(resp) = v.get("response") {
                        let mut completed_text = String::new();
                        let mut final_calls: Vec<ToolCallOut> = Vec::new();
                        let mut final_usage = UsageOut::default();
                        collect_responses_output(
                            resp,
                            &mut completed_text,
                            &mut final_calls,
                            &mut final_usage,
                        );
                        if content.is_empty() && !completed_text.is_empty() {
                            content = completed_text.clone();
                            on_text(&completed_text);
                        }
                        if !final_calls.is_empty() {
                            tool_calls = final_calls;
                        }
                        if final_usage.input_tokens > 0 || final_usage.output_tokens > 0 {
                            usage = final_usage;
                        }
                        if let Some(status_s) = resp.get("status").and_then(|x| x.as_str()) {
                            finish_reason = status_s.to_string();
                        }
                    }
                }
                "response.failed" | "error" => {
                    let msg = v
                        .pointer("/response/error/message")
                        .or_else(|| v.pointer("/error/message"))
                        .or_else(|| v.get("message"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("Ошибка Responses API");
                    return Err(msg.to_string());
                }
                _ => {}
            }
            Ok(())
        })
        .await;
        if let Err(e) = parse_res {
            if e == "__ABORTED__" || *abort.borrow() {
                return Err(("__ABORTED__".into(), 0, String::new()));
            }
            return Err((
                crate::util::redact_secrets(&e, &[api_key]),
                status,
                String::new(),
            ));
        }
    }
    Ok(StreamResult {
        content,
        reasoning,
        tool_calls,
        usage,
        finish_reason,
    })
}

fn collect_responses_output(
    resp: &Value,
    content: &mut String,
    tool_calls: &mut Vec<ToolCallOut>,
    usage: &mut UsageOut,
) {
    if let Some(output) = resp.get("output").and_then(|x| x.as_array()) {
        for item in output {
            match item.get("type").and_then(|x| x.as_str()) {
                Some("function_call") => {
                    let id = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let name = item
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let args = item
                        .get("arguments")
                        .and_then(|x| x.as_str())
                        .unwrap_or("{}")
                        .to_string();
                    if !name.is_empty()
                        && !tool_calls
                            .iter()
                            .any(|t| !id.is_empty() && t.id == id && t.name == name)
                    {
                        tool_calls.push(ToolCallOut {
                            id: if id.is_empty() {
                                format!("call_{}_{}", now_ms(), tool_calls.len())
                            } else {
                                id
                            },
                            name,
                            arguments: args,
                        });
                    }
                }
                Some("message") => {
                    if let Some(parts) = item.get("content").and_then(|x| x.as_array()) {
                        for p in parts {
                            if matches!(
                                p.get("type").and_then(|x| x.as_str()),
                                Some("output_text") | Some("text")
                            ) {
                                if let Some(t) = p.get("text").and_then(|x| x.as_str()) {
                                    content.push_str(t);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(u) = resp.get("usage") {
        apply_usage(
            usage,
            json_i64(u.get("input_tokens")),
            json_i64(u.get("output_tokens")),
            json_i64(u.get("total_tokens")),
            json_i64(u.pointer("/output_tokens_details/reasoning_tokens")),
            json_i64(u.pointer("/input_tokens_details/cached_tokens")),
            None,
        );
    }
}

// ---------------------------------------------------------------------------
// Anthropic Messages API

async fn stream_anthropic(
    provider: &Value,
    model: &Value,
    messages: &[LlmMessage],
    tools: &[LlmToolDef],
    abort: &mut watch::Receiver<bool>,
    on_text: &mut (dyn FnMut(&str) + Send),
    on_reasoning: &mut (dyn FnMut(&str) + Send),
) -> Result<StreamResult, String> {
    let mut base = env_trim(
        provider["baseUrl"]
            .as_str()
            .unwrap_or("https://api.anthropic.com"),
    );
    if base.ends_with("/v1") {
        base.truncate(base.len() - 3);
    }
    let url = format!("{base}/v1/messages");
    let mut system_parts: Vec<String> = Vec::new();
    let mut chat: Vec<Value> = Vec::new();
    let push_msg = |role: &str, block: Value, chat: &mut Vec<Value>| {
        if let Some(last) = chat.last_mut() {
            if last.get("role").and_then(|v| v.as_str()) == Some(role) {
                if let Some(arr) = last.get_mut("content").and_then(|c| c.as_array_mut()) {
                    arr.push(block);
                    return;
                }
            }
        }
        chat.push(json!({ "role": role, "content": [block] }));
    };
    for m in messages {
        match m.role.as_str() {
            "system" => {
                if !m.content.trim().is_empty() {
                    system_parts.push(m.content.clone());
                }
            }
            "user" => push_msg(
                "user",
                json!({ "type": "text", "text": m.content }),
                &mut chat,
            ),
            "assistant" => {
                if !m.content.trim().is_empty() {
                    push_msg(
                        "assistant",
                        json!({ "type": "text", "text": m.content }),
                        &mut chat,
                    );
                }
                for tc in &m.tool_calls {
                    let input: Value =
                        serde_json::from_str(&tc.arguments).unwrap_or_else(|_| json!({}));
                    push_msg(
                        "assistant",
                        json!({ "type": "tool_use", "id": tc.id, "name": tc.name, "input": input }),
                        &mut chat,
                    );
                }
            }
            "tool" => push_msg(
                "user",
                json!({
                    "type": "tool_result",
                    "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                    "content": m.content,
                    "is_error": m.is_error,
                }),
                &mut chat,
            ),
            _ => push_msg(
                "user",
                json!({ "type": "text", "text": m.content }),
                &mut chat,
            ),
        }
    }
    if chat.is_empty() {
        chat.push(json!({ "role": "user", "content": [{ "type": "text", "text": " " }] }));
    }
    let max_tokens = model
        .get("outputLimit")
        .and_then(|v| v.as_i64())
        .unwrap_or(8192)
        .clamp(256, 64000);
    let mut body = json!({
        "model": model["id"],
        "max_tokens": max_tokens,
        "messages": chat,
        "stream": true,
    });
    if !system_parts.is_empty() {
        body["system"] = json!(system_parts.join("\n\n"));
    }
    if !tools.is_empty() {
        body["tools"] = Value::Array(
            tools
                .iter()
                .map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.parameters }))
                .collect(),
        );
    }
    let api_key = provider["apiKey"].as_str().unwrap_or("");
    let res = client(300)
        .post(&url)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .header("Accept", "text/event-stream")
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            crate::util::redact_secrets(
                &format!("Не удалось подключиться к Anthropic: {e}"),
                &[api_key],
            )
        })?;
    let status = res.status().as_u16();
    if status >= 400 {
        let text = res.text().await.unwrap_or_default();
        return Err(api_error(status, &text, api_key));
    }
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut usage = UsageOut::default();
    let mut finish_reason = String::new();
    let mut blocks: std::collections::BTreeMap<i64, (String, String, String, String)> =
        std::collections::BTreeMap::new();
    let res_parse = read_sse(res, abort, |_ev, v| {
        let ty = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
        match ty {
            "message_start" => {
                if let Some(u) = v.pointer("/message/usage") {
                    apply_usage(
                        &mut usage,
                        json_i64(u.get("input_tokens")),
                        json_i64(u.get("output_tokens")),
                        None,
                        None,
                        json_i64(u.get("cache_read_input_tokens")),
                        json_i64(u.get("cache_creation_input_tokens")),
                    );
                }
            }
            "content_block_start" => {
                let idx = v.get("index").and_then(|x| x.as_i64()).unwrap_or(0);
                if let Some(cb) = v.get("content_block") {
                    let ctype = cb.get("type").and_then(|x| x.as_str()).unwrap_or("");
                    match ctype {
                        "tool_use" => {
                            let id = cb
                                .get("id")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            let name = cb
                                .get("name")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            let initial = cb
                                .get("input")
                                .filter(|i| i.is_object())
                                .map(|i| i.to_string())
                                .unwrap_or_default();
                            blocks.insert(idx, ("tool_use".into(), name, id, initial));
                        }
                        "text" => {
                            blocks.insert(
                                idx,
                                ("text".into(), String::new(), String::new(), String::new()),
                            );
                            if let Some(t) = cb.get("text").and_then(|x| x.as_str()) {
                                if !t.is_empty() {
                                    content.push_str(t);
                                    on_text(t);
                                }
                            }
                        }
                        "thinking" => {
                            blocks.insert(
                                idx,
                                (
                                    "thinking".into(),
                                    String::new(),
                                    String::new(),
                                    String::new(),
                                ),
                            );
                        }
                        _ => {}
                    }
                }
            }
            "content_block_delta" => {
                let idx = v.get("index").and_then(|x| x.as_i64()).unwrap_or(0);
                if let Some(delta) = v.get("delta") {
                    match delta.get("type").and_then(|x| x.as_str()).unwrap_or("") {
                        "text_delta" => {
                            if let Some(t) = delta.get("text").and_then(|x| x.as_str()) {
                                content.push_str(t);
                                on_text(t);
                            }
                        }
                        "thinking_delta" => {
                            if let Some(t) = delta.get("thinking").and_then(|x| x.as_str()) {
                                reasoning.push_str(t);
                                on_reasoning(t);
                            }
                        }
                        "input_json_delta" => {
                            if let Some(partial) =
                                delta.get("partial_json").and_then(|x| x.as_str())
                            {
                                if let Some(entry) = blocks.get_mut(&idx) {
                                    if entry.3 == "{}" {
                                        entry.3.clear();
                                    }
                                    entry.3.push_str(partial);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            "message_delta" => {
                if let Some(u) = v.get("usage") {
                    apply_usage(
                        &mut usage,
                        None,
                        json_i64(u.get("output_tokens")),
                        None,
                        None,
                        None,
                        None,
                    );
                }
                if let Some(sr) = v.pointer("/delta/stop_reason").and_then(|x| x.as_str()) {
                    finish_reason = sr.to_string();
                }
            }
            "error" => {
                let msg = v
                    .pointer("/error/message")
                    .and_then(|x| x.as_str())
                    .unwrap_or("Ошибка Anthropic");
                return Err(msg.to_string());
            }
            _ => {}
        }
        Ok(())
    })
    .await;
    if let Err(e) = res_parse {
        if e == "__ABORTED__" || *abort.borrow() {
            return Err("__ABORTED__".into());
        }
        return Err(crate::util::redact_secrets(&e, &[api_key]));
    }
    let mut tool_calls: Vec<ToolCallOut> = Vec::new();
    for (idx, (ty, name, id, args)) in blocks {
        if ty == "tool_use" {
            let arguments = if args.trim().is_empty() || args == "{}" {
                "{}".to_string()
            } else if serde_json::from_str::<Value>(&args).is_ok() {
                args
            } else {
                let _ = idx;
                "{}".to_string()
            };
            tool_calls.push(ToolCallOut {
                id: if id.is_empty() {
                    format!("call_{}_{}", now_ms(), idx)
                } else {
                    id
                },
                name,
                arguments,
            });
        }
    }
    Ok(StreamResult {
        content,
        reasoning,
        tool_calls,
        usage,
        finish_reason,
    })
}

// ---------------------------------------------------------------------------
// Google Gemini API

async fn stream_gemini(
    provider: &Value,
    model: &Value,
    messages: &[LlmMessage],
    tools: &[LlmToolDef],
    abort: &mut watch::Receiver<bool>,
    on_text: &mut (dyn FnMut(&str) + Send),
    on_reasoning: &mut (dyn FnMut(&str) + Send),
) -> Result<StreamResult, String> {
    let mut base = env_trim(
        provider["baseUrl"]
            .as_str()
            .unwrap_or("https://generativelanguage.googleapis.com"),
    );
    for suffix in ["/v1beta", "/v1"] {
        if base.ends_with(suffix) {
            base.truncate(base.len() - suffix.len());
            break;
        }
    }
    let api_key = provider["apiKey"].as_str().unwrap_or("");
    let model_id = model["id"]
        .as_str()
        .unwrap_or("")
        .trim_start_matches("models/");
    let url = format!("{base}/v1beta/models/{model_id}:streamGenerateContent?alt=sse");
    let mut system_parts: Vec<String> = Vec::new();
    let mut contents: Vec<Value> = Vec::new();
    let append_part = |role: &str, part: Value, contents: &mut Vec<Value>| {
        if let Some(last) = contents.last_mut() {
            if last.get("role").and_then(|v| v.as_str()) == Some(role) {
                if let Some(parts) = last.get_mut("parts").and_then(|p| p.as_array_mut()) {
                    parts.push(part);
                    return;
                }
            }
        }
        contents.push(json!({ "role": role, "parts": [part] }));
    };
    for m in messages {
        match m.role.as_str() {
            "system" => system_parts.push(m.content.clone()),
            "user" => append_part("user", json!({ "text": m.content }), &mut contents),
            "assistant" => {
                if !m.content.trim().is_empty() {
                    append_part("model", json!({ "text": m.content }), &mut contents);
                }
                for tc in &m.tool_calls {
                    let args: Value =
                        serde_json::from_str(&tc.arguments).unwrap_or_else(|_| json!({}));
                    append_part(
                        "model",
                        json!({ "functionCall": { "name": tc.name, "args": args } }),
                        &mut contents,
                    );
                }
            }
            "tool" => {
                let name = m.name.clone().unwrap_or_default();
                append_part(
                    "user",
                    json!({ "functionResponse": { "name": name, "response": { "result": m.content } } }),
                    &mut contents,
                );
            }
            _ => append_part("user", json!({ "text": m.content }), &mut contents),
        }
    }
    let mut body = json!({ "contents": contents });
    if !system_parts.is_empty() {
        body["systemInstruction"] = json!({ "parts": [{ "text": system_parts.join("\n\n") }] });
    }
    if !tools.is_empty() {
        let decls: Vec<Value> = tools
            .iter()
            .map(|t| {
                let schema = sanitize_gemini_schema(&t.parameters);
                json!({ "name": t.name, "description": t.description, "parameters": schema })
            })
            .collect();
        body["tools"] = json!([{ "functionDeclarations": decls }]);
    }
    let res = client(300)
        .post(&url)
        .header("x-goog-api-key", api_key)
        .header("Accept", "text/event-stream")
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            crate::util::redact_secrets(
                &format!("Не удалось подключиться к Google Gemini: {e}"),
                &[api_key],
            )
        })?;
    let status = res.status().as_u16();
    if status >= 400 {
        let text = res.text().await.unwrap_or_default();
        return Err(api_error(status, &text, api_key));
    }
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut usage = UsageOut::default();
    let mut finish_reason = String::new();
    let mut tool_calls: Vec<ToolCallOut> = Vec::new();
    let res_parse = read_sse(res, abort, |_ev, v| {
        if let Some(err) = v.get("error") {
            return Err(err
                .get("message")
                .and_then(|x| x.as_str())
                .unwrap_or("Ошибка Gemini")
                .to_string());
        }
        if let Some(u) = v.get("usageMetadata") {
            apply_usage(
                &mut usage,
                json_i64(u.get("promptTokenCount")),
                json_i64(u.get("candidatesTokenCount")),
                json_i64(u.get("totalTokenCount")),
                json_i64(u.get("thoughtsTokenCount")),
                json_i64(u.get("cachedContentTokenCount")),
                None,
            );
        }
        if let Some(cand) = v.pointer("/candidates/0") {
            if let Some(fr) = cand.get("finishReason").and_then(|x| x.as_str()) {
                finish_reason = fr.to_string();
            }
            if let Some(parts) = cand.pointer("/content/parts").and_then(|x| x.as_array()) {
                for part in parts {
                    if let Some(fc) = part.get("functionCall") {
                        let name = fc
                            .get("name")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string();
                        if !name.is_empty() {
                            let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                            let args_str = if args.is_object() || args.is_array() {
                                args.to_string()
                            } else {
                                "{}".into()
                            };
                            tool_calls.push(ToolCallOut {
                                id: format!("call_{}_{}", now_ms(), tool_calls.len()),
                                name,
                                arguments: args_str,
                            });
                        }
                    } else if let Some(t) = part.get("text").and_then(|x| x.as_str()) {
                        if part.get("thought").and_then(|x| x.as_bool()) == Some(true) {
                            reasoning.push_str(t);
                            on_reasoning(t);
                        } else {
                            content.push_str(t);
                            on_text(t);
                        }
                    }
                }
            }
        }
        Ok(())
    })
    .await;
    if let Err(e) = res_parse {
        if e == "__ABORTED__" || *abort.borrow() {
            return Err("__ABORTED__".into());
        }
        return Err(crate::util::redact_secrets(&e, &[api_key]));
    }
    Ok(StreamResult {
        content,
        reasoning,
        tool_calls,
        usage,
        finish_reason,
    })
}

fn sanitize_gemini_schema(schema: &Value) -> Value {
    // Gemini supports a subset of JSON Schema; strip unsupported keys like additionalProperties/$schema.
    match schema {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "additionalProperties" | "$schema" | "default" | "title"
                ) {
                    continue;
                }
                out.insert(k.clone(), sanitize_gemini_schema(v));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_gemini_schema).collect()),
        other => other.clone(),
    }
}

// ---------------------------------------------------------------------------
// OpenCode bridge (stateless text prompt)

pub async fn stream_bridge(
    prompt: &str,
    tools: &[LlmToolDef],
    model: &Value,
    workspace: &str,
    abort: &mut watch::Receiver<bool>,
    on_text: &mut (dyn FnMut(&str) + Send),
) -> Result<StreamResult, String> {
    let model_id = model
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let text = generate_via_opencode(prompt, &model_id, workspace, abort.clone())
        .await
        .map_err(|e| {
            if e == "__ABORTED__" {
                "__ABORTED__".into()
            } else {
                e
            }
        })?;
    let parsed = parse_bridge_output(&text, tools);
    let visible = if parsed.content.is_empty() && !parsed.tool_calls.is_empty() {
        String::new()
    } else {
        parsed.content.clone()
    };
    if !visible.is_empty() {
        on_text(&visible);
    }
    let usage = UsageOut {
        input_tokens: estimate_tokens(prompt),
        output_tokens: estimate_tokens(&text),
        total_tokens: estimate_tokens(prompt) + estimate_tokens(&text),
        estimated: true,
        ..Default::default()
    };
    let finish_reason = if parsed.tool_calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    Ok(StreamResult {
        content: parsed.content,
        reasoning: String::new(),
        tool_calls: parsed.tool_calls,
        usage,
        finish_reason: finish_reason.into(),
    })
}

pub async fn stream_custom_bridge(
    prompt: &str,
    tools: &[LlmToolDef],
    provider: &Value,
    workspace: &str,
    abort: &mut watch::Receiver<bool>,
    on_text: &mut (dyn FnMut(&str) + Send),
) -> Result<StreamResult, String> {
    let base = provider
        .get("baseUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let id = base.strip_prefix("bridge://").unwrap_or("");
    let Some(bridge) = store::get_custom_bridge(id) else {
        return Err("Мост не найден или отключён. Включите его в настройках → «Мосты».".into());
    };
    let command = bridge.get("command").and_then(|v| v.as_str()).unwrap_or("");
    let text =
        crate::custom_bridge::run_bridge_command(command, prompt, workspace, 300, abort.clone())
            .await?;
    let parsed = parse_bridge_output(&text, tools);
    if !parsed.content.is_empty() {
        on_text(&parsed.content);
    }
    let usage = UsageOut {
        input_tokens: estimate_tokens(prompt),
        output_tokens: estimate_tokens(&text),
        total_tokens: estimate_tokens(prompt) + estimate_tokens(&text),
        estimated: true,
        ..Default::default()
    };
    let finish_reason = if parsed.tool_calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    Ok(StreamResult {
        content: parsed.content,
        reasoning: String::new(),
        tool_calls: parsed.tool_calls,
        usage,
        finish_reason: finish_reason.into(),
    })
}

// ---------------------------------------------------------------------------
// Dispatcher

fn provider_model_ids(provider: &Value, model: &Value) -> (String, String) {
    (
        provider
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        model
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    )
}

#[allow(clippy::too_many_arguments)]
pub async fn stream_model(
    provider: &Value,
    model: &Value,
    messages: &[LlmMessage],
    tools: &[LlmToolDef],
    workspace: &str,
    abort: &mut watch::Receiver<bool>,
    on_text: &mut (dyn FnMut(&str) + Send),
    on_reasoning: &mut (dyn FnMut(&str) + Send),
) -> Result<StreamResult, String> {
    let kind = provider
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("openai");
    match kind {
        "opencode" => {
            // Text-only bridge with prompt built by the agent.
            let prompt = messages
                .last()
                .map(|m| m.content.clone())
                .unwrap_or_default();
            let (_, model_id) = provider_model_ids(provider, model);
            let text = generate_via_opencode(&prompt, &model_id, workspace, abort.clone())
                .await
                .map_err(|e| {
                    if e == "__ABORTED__" {
                        "__ABORTED__".into()
                    } else {
                        e
                    }
                })?;
            on_text(&text);
            let usage = UsageOut {
                input_tokens: estimate_tokens(&prompt),
                output_tokens: estimate_tokens(&text),
                total_tokens: estimate_tokens(&prompt) + estimate_tokens(&text),
                estimated: true,
                ..Default::default()
            };
            let parsed = parse_bridge_output(&text, tools);
            if parsed.tool_calls.is_empty() {
                return Ok(StreamResult {
                    content: parsed.content,
                    reasoning: String::new(),
                    tool_calls: vec![],
                    usage,
                    finish_reason: "stop".into(),
                });
            }
            Ok(StreamResult {
                content: parsed.content,
                reasoning: String::new(),
                tool_calls: parsed.tool_calls,
                usage,
                finish_reason: "tool_calls".into(),
            })
        }
        "anthropic" => {
            stream_anthropic(
                provider,
                model,
                messages,
                tools,
                abort,
                on_text,
                on_reasoning,
            )
            .await
        }
        "google" => {
            stream_gemini(
                provider,
                model,
                messages,
                tools,
                abort,
                on_text,
                on_reasoning,
            )
            .await
        }
        _ => {
            let transport = provider
                .get("transport")
                .and_then(|v| v.as_str())
                .unwrap_or("auto");
            if transport == "responses" {
                return stream_openai_responses(
                    provider,
                    model,
                    messages,
                    tools,
                    abort,
                    on_text,
                    on_reasoning,
                )
                .await
                .map_err(|(msg, _, _)| {
                    if msg == "__ABORTED__" {
                        "__ABORTED__".into()
                    } else {
                        msg
                    }
                });
            }
            match stream_openai_chat(
                provider,
                model,
                messages,
                tools,
                abort,
                on_text,
                on_reasoning,
            )
            .await
            {
                Ok(r) => Ok(r),
                Err((msg, 0, _)) if msg == "__ABORTED__" || *abort.borrow() => {
                    Err("__ABORTED__".into())
                }
                Err((_msg, status, raw))
                    if transport == "auto" && needs_responses_fallback(status, &raw) =>
                {
                    stream_openai_responses(
                        provider,
                        model,
                        messages,
                        tools,
                        abort,
                        on_text,
                        on_reasoning,
                    )
                    .await
                    .map_err(|(m, _, _)| {
                        if m == "__ABORTED__" {
                            "__ABORTED__".into()
                        } else {
                            m
                        }
                    })
                }
                Err((msg, _, _)) => Err(msg),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// OpenCode bridge text protocol parser

pub struct ParsedBridgeOutput {
    pub content: String,
    pub tool_calls: Vec<ToolCallOut>,
}

fn decode_xml_entities(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn find_xml_blocks(text: &str, tag: &str) -> Vec<(usize, usize, String)> {
    // Returns (start, end, inner) for <tag ...>...</tag> or self-closing <tag .../>.
    let mut out = Vec::new();
    let lower = text.to_lowercase();
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}>");
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find(&open_pat) {
        let start = cursor + rel;
        let after = &text[start + open_pat.len()..];
        let Some(gt_rel) = after.find('>') else { break };
        let gt = start + open_pat.len() + gt_rel;
        if text[start..=gt].ends_with("/>") {
            out.push((start, gt + 1, String::new()));
            cursor = gt + 1;
            continue;
        }
        let Some(close_rel) = lower[gt + 1..].find(&close_pat) else {
            break;
        };
        let close_start = gt + 1 + close_rel;
        let end = close_start + close_pat.len();
        out.push((start, end, text[gt + 1..close_start].to_string()));
        cursor = end;
    }
    out
}

fn coerce_param(raw: &str, prop_schema: Option<&Value>) -> Value {
    let text = decode_xml_entities(raw);
    let ty = prop_schema
        .and_then(|s| s.get("type"))
        .and_then(|t| t.as_str())
        .unwrap_or("string");
    match ty {
        "boolean" => {
            if text.trim().eq_ignore_ascii_case("true") {
                Value::Bool(true)
            } else if text.trim().eq_ignore_ascii_case("false") {
                Value::Bool(false)
            } else {
                Value::String(text)
            }
        }
        "integer" | "number" => match text.trim().parse::<f64>() {
            Ok(n) if ty == "integer" => json!(n as i64),
            Ok(n) => json!(n),
            Err(_) => Value::String(text),
        },
        "object" | "array" => serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)),
        _ => Value::String(text),
    }
}

fn parse_tool_call_json(
    raw: &str,
    allowed: &std::collections::HashSet<String>,
) -> Option<ToolCallOut> {
    let cleaned = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let mut value: Value = serde_json::from_str(cleaned).ok()?;
    if let Value::String(s) = &value {
        value = serde_json::from_str(s).ok()?;
    }
    let obj = value.as_object()?;
    let name = obj
        .get("name")
        .or_else(|| obj.get("tool"))
        .or_else(|| obj.get("tool_name"))
        .or_else(|| obj.get("function").and_then(|f| f.get("name")))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if name.is_empty() || !allowed.contains(&name) {
        return None;
    }
    let args = obj
        .get("arguments")
        .or_else(|| obj.get("args"))
        .or_else(|| obj.get("parameters"))
        .or_else(|| obj.get("input"))
        .or_else(|| obj.get("function").and_then(|f| f.get("arguments")))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let args_str = match args {
        Value::String(s) => match serde_json::from_str::<Value>(&s) {
            Ok(_) => s,
            Err(_) => s,
        },
        other => other.to_string(),
    };
    Some(ToolCallOut {
        id: String::new(),
        name,
        arguments: args_str,
    })
}

pub fn parse_bridge_output(raw: &str, tools: &[LlmToolDef]) -> ParsedBridgeOutput {
    let allowed: std::collections::HashSet<String> = tools.iter().map(|t| t.name.clone()).collect();
    let schema_map: std::collections::HashMap<String, Value> = tools
        .iter()
        .map(|t| (t.name.clone(), t.parameters.clone()))
        .collect();
    let normalized = raw
        .replace("<\u{ff5c}DSML\u{ff5c}", "<")
        .replace("</\u{ff5c}DSML\u{ff5c}", "</");
    let mut calls: Vec<ToolCallOut> = Vec::new();
    let mut removed_ranges: Vec<(usize, usize)> = Vec::new();

    // <tool_call>{json}</tool_call>
    for (s, e, inner) in find_xml_blocks(&normalized, "tool_call") {
        removed_ranges.push((s, e));
        let cleaned = inner
            .trim()
            .trim_start_matches("```json")
            .trim_start_matches("```")
            .trim_end_matches("```")
            .trim();
        if let Ok(v) = serde_json::from_str::<Value>(cleaned) {
            if let Some(arr) = v.get("tool_calls").and_then(|t| t.as_array()) {
                for item in arr {
                    if let Some(tc) = parse_tool_call_json(&item.to_string(), &allowed) {
                        calls.push(tc);
                    }
                }
                continue;
            }
        }
        if let Some(tc) = parse_tool_call_json(cleaned, &allowed) {
            calls.push(tc);
        }
    }

    // <invoke name="..."><parameter name="...">...</parameter></invoke>
    let mut parsed_invoke = false;
    let param_re = regex::Regex::new(r#"(?s)<parameter\s+name="([^"]+)"[^>]*>(.*?)</parameter>"#)
        .expect("static parameter regex");
    for (s, e, inner) in find_xml_blocks(&normalized, "invoke") {
        let tag_text = &normalized[s..e];
        let open_end = tag_text.find('>').map(|i| s + i).unwrap_or(s);
        let attrs = &normalized[s..open_end];
        let name = RegexLite::attr(attrs, "name").unwrap_or_default();
        if name.is_empty() || !allowed.contains(&name) {
            continue;
        }
        parsed_invoke = true;
        removed_ranges.push((s, e));
        let mut args = Map::new();
        let schema_props = schema_map.get(&name).and_then(|p| p.get("properties"));
        // parse parameters within inner with a lightweight scanner
        for cap in param_re.captures_iter(&inner) {
            let pname = cap[1].to_string();
            let raw_val = &cap[2];
            let prop_schema = schema_props.and_then(|props| props.get(&pname));
            args.insert(pname, coerce_param(raw_val, prop_schema));
        }
        calls.push(ToolCallOut {
            id: String::new(),
            name,
            arguments: Value::Object(args).to_string(),
        });
    }

    // Peek at content (with invoke blocks removed) for bare JSON / fenced call when no XML calls found.
    removed_ranges.sort();
    let mut content = String::new();
    let mut last = 0usize;
    for (s, e) in &removed_ranges {
        if *s >= last {
            content.push_str(&normalized[last..*s]);
            last = *e;
        }
    }
    content.push_str(&normalized[last.min(normalized.len())..]);
    if parsed_invoke || !calls.is_empty() {
        content = content
            .replace("<tool_call>", "")
            .replace("</tool_call>", "")
            .replace("<calls>", "")
            .replace("</calls>", "");
    }

    if calls.is_empty() {
        let trimmed = content.trim();
        let mut candidate = trimmed.to_string();
        let fence_re = regex::Regex::new(r"(?s)```(?:json)?\s*(.*?)```").unwrap();
        if let Some(cap) = fence_re.captures(trimmed) {
            candidate = cap[1].trim().to_string();
        }
        if candidate.starts_with('{') || candidate.starts_with('[') {
            if let Ok(v) = serde_json::from_str::<Value>(&candidate) {
                if let Some(arr) = v.get("tool_calls").and_then(|t| t.as_array()) {
                    for item in arr {
                        if let Some(tc) = parse_tool_call_json(&item.to_string(), &allowed) {
                            calls.push(tc);
                        }
                    }
                    if !calls.is_empty() {
                        content = String::new();
                    }
                } else if let Some(tc) = parse_tool_call_json(&candidate, &allowed) {
                    calls.push(tc);
                    content = String::new();
                }
            }
        }
    }

    for (i, tc) in calls.iter_mut().enumerate() {
        if tc.id.is_empty() {
            tc.id = format!("oc_{}_{}", now_ms(), i);
        }
    }
    ParsedBridgeOutput {
        content: content.trim().to_string(),
        tool_calls: calls,
    }
}

// Minimal helpers used only by the bridge parser.
struct RegexLite;
impl RegexLite {
    fn attr(tag: &str, name: &str) -> Option<String> {
        let re = regex::Regex::new(&format!(r#"{}\s*=\s*"([^"]*)""#, regex::escape(name))).ok()?;
        re.captures(tag).map(|c| c[1].to_string())
    }
}

#[allow(dead_code)]
pub fn trim_text(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!(
            "{}\n… [сокращено: {} символов]",
            truncate_chars(s, max),
            s.chars().count() - max
        )
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Vec<LlmToolDef> {
        vec![LlmToolDef {
            name: "read_file".into(),
            description: "Read a file".into(),
            parameters: json!({
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }),
        }]
    }

    #[test]
    fn parses_json_tool_call_block() {
        let raw = "<tool_call>{\"name\":\"read_file\",\"arguments\":{\"path\":\"README.md\"}}</tool_call>";
        let parsed = parse_bridge_output(raw, &tools());
        assert_eq!(parsed.content, "");
        assert_eq!(parsed.tool_calls.len(), 1);
        assert_eq!(parsed.tool_calls[0].name, "read_file");
        let args: Value = serde_json::from_str(&parsed.tool_calls[0].arguments).unwrap();
        assert_eq!(args["path"], "README.md");
    }

    #[test]
    fn parses_xml_invoke_tool_call() {
        let raw = "Checking.\n<invoke name=\"read_file\"><parameter name=\"path\">src/main.rs</parameter></invoke>";
        let parsed = parse_bridge_output(raw, &tools());
        assert_eq!(parsed.tool_calls.len(), 1);
        assert_eq!(parsed.tool_calls[0].name, "read_file");
        let args: Value = serde_json::from_str(&parsed.tool_calls[0].arguments).unwrap();
        assert_eq!(args["path"], "src/main.rs");
        assert!(parsed.content.contains("Checking."));
    }

    #[test]
    fn ignores_unknown_tool_names_in_bare_json() {
        let raw = "{\"name\":\"delete_everything\",\"arguments\":{}}";
        let parsed = parse_bridge_output(raw, &tools());
        assert!(parsed.tool_calls.is_empty());
        assert!(parsed.content.contains("delete_everything"));
    }

    #[test]
    fn decodes_xml_entities() {
        assert_eq!(
            decode_xml_entities("a &lt; b &amp;&amp; c &gt; d &quot;q&quot; &apos;s&apos;"),
            "a < b && c > d \"q\" 's'"
        );
    }

    #[test]
    fn gemini_schema_strips_unsupported_keys_recursively() {
        let schema = json!({
            "type": "object",
            "$schema": "http://json-schema.org/draft-07/schema#",
            "additionalProperties": false,
            "title": "X",
            "properties": {
                "path": { "type": "string", "default": "a", "title": "Path" }
            }
        });
        let out = sanitize_gemini_schema(&schema);
        assert!(out.get("$schema").is_none());
        assert!(out.get("additionalProperties").is_none());
        assert!(out.get("title").is_none());
        assert_eq!(out["properties"]["path"]["type"], "string");
        assert!(out["properties"]["path"].get("default").is_none());
    }

    #[test]
    fn detects_responses_fallback_only_for_relevant_errors() {
        assert!(needs_responses_fallback(
            404,
            r#"{"error":"chat_completions_disabled"}"#
        ));
        assert!(needs_responses_fallback(
            400,
            "Use /responses instead; this endpoint is not supported"
        ));
        assert!(!needs_responses_fallback(401, "chat_completions_disabled"));
        assert!(!needs_responses_fallback(400, "invalid json"));
    }
}
