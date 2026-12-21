use crate::llm::{
    estimate_tokens, stream_bridge, stream_custom_bridge, stream_model, LlmMessage, LlmToolDef,
    StreamResult, ToolCallOut,
};
use crate::mcp::{call_mcp_exposed_tool, get_mcp_tool_defs, is_mcp_tool_name};
use crate::store;
use crate::tools::{execute_tool, resolve_inside_workspace, ChangeDraft};
use crate::util::{date_ymd, new_id, now_ms, truncate_chars};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use tokio::sync::{oneshot, watch};

const MAX_AGENT_STEPS: usize = 32;
const MAX_ATTACHMENT_BYTES: u64 = 200_000;
const MAX_ATTACHMENT_CHARS: usize = 45_000;

struct PendingApproval {
    session_id: String,
    tool_name: String,
    tx: oneshot::Sender<String>,
}

struct AgentState {
    runs: HashMap<String, watch::Sender<bool>>,
    pending: HashMap<String, PendingApproval>,
    allowed: HashMap<String, HashSet<String>>,
}

fn agent() -> &'static Mutex<AgentState> {
    static STATE: OnceLock<Mutex<AgentState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(AgentState {
            runs: HashMap::new(),
            pending: HashMap::new(),
            allowed: HashMap::new(),
        })
    })
}

pub fn is_session_running(session_id: &str) -> bool {
    agent().lock().unwrap().runs.contains_key(session_id)
}

pub fn has_active_runs() -> bool {
    !agent().lock().unwrap().runs.is_empty()
}

pub fn abort_session(session_id: &str) {
    let mut st = agent().lock().unwrap();
    if let Some(tx) = st.runs.get(session_id) {
        let _ = tx.send(true);
    }
    let ids: Vec<String> = st
        .pending
        .iter()
        .filter(|(_, p)| p.session_id == session_id)
        .map(|(id, _)| id.clone())
        .collect();
    for id in ids {
        if let Some(p) = st.pending.remove(&id) {
            let _ = p.tx.send("aborted".into());
        }
    }
}

pub fn abort_all_runs() {
    let ids: Vec<String> = agent().lock().unwrap().runs.keys().cloned().collect();
    for id in ids {
        abort_session(&id);
    }
}

pub fn approve_tool(session_id: &str, tool_message_id: &str, decision: &str) {
    let mut st = agent().lock().unwrap();
    let Some(p) = st.pending.remove(tool_message_id) else {
        return;
    };
    if p.session_id != session_id {
        return;
    }
    if decision == "session" {
        st.allowed
            .entry(session_id.to_string())
            .or_default()
            .insert(p.tool_name.clone());
    }
    let _ = p.tx.send(decision.to_string());
}

// ---------------------------------------------------------------------------
// Attachments, prompts and message conversion

fn read_attachment_block(workspace: &str, path: &str, strict: bool) -> Result<String, String> {
    match resolve_inside_workspace(workspace, path) {
        Ok((abs, rel)) => {
            let fail = |msg: String| -> Result<String, String> {
                if strict {
                    Err(format!("Не удалось прикрепить {path}: {msg}"))
                } else {
                    Ok(format!("<attached_file path=\"{path}\">\n[файл сейчас недоступен: {msg}]\n</attached_file>"))
                }
            };
            let meta = match std::fs::metadata(&abs) {
                Ok(m) => m,
                Err(e) => return fail(e.to_string()),
            };
            if meta.is_dir() {
                return fail("это папка, а не файл".into());
            }
            if meta.len() > MAX_ATTACHMENT_BYTES {
                return fail(format!("файл больше {} КБ", MAX_ATTACHMENT_BYTES / 1000));
            }
            let buf = match std::fs::read(&abs) {
                Ok(b) => b,
                Err(e) => return fail(e.to_string()),
            };
            if buf.iter().take(8000).any(|b| *b == 0) {
                return fail("бинарный файл".into());
            }
            let text = String::from_utf8_lossy(&buf).to_string();
            let (text, truncated) = if text.chars().count() > MAX_ATTACHMENT_CHARS {
                (
                    text.chars().take(MAX_ATTACHMENT_CHARS).collect::<String>(),
                    true,
                )
            } else {
                (text, false)
            };
            Ok(format!(
                "<attached_file path=\"{rel}\">\n{}{}\n</attached_file>",
                text,
                if truncated {
                    "\n… [файл сокращён]"
                } else {
                    ""
                }
            ))
        }
        Err(e) => {
            if strict {
                Err(format!("Не удалось прикрепить {path}: {e}"))
            } else {
                Ok(format!("<attached_file path=\"{path}\">\n[файл сейчас недоступен: {e}]\n</attached_file>"))
            }
        }
    }
}

fn format_user_content(workspace: &str, msg: &Value) -> String {
    let content = msg.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let attachments = msg
        .get("attachments")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if attachments.is_empty() {
        return if content.is_empty() {
            " ".into()
        } else {
            content.to_string()
        };
    }
    let blocks: Vec<String> = attachments
        .iter()
        .filter_map(|a| a.get("path").and_then(|v| v.as_str()))
        .map(|p| read_attachment_block(workspace, p, false).unwrap_or_default())
        .collect();
    let joined = format!("{}\n\n{}", content, blocks.join("\n\n"));
    joined.trim().to_string()
}

fn enabled_skills_brief(workspace: &str) -> Vec<Value> {
    crate::skills::enabled_skills_for(workspace)
}

fn build_system_prompt(session: &Value, pinned: &[Value]) -> String {
    let workspace = session["workspace"].as_str().unwrap_or("");
    let mode = session["mode"].as_str().unwrap_or("build");
    let platform = if cfg!(target_os = "windows") {
        "Windows (PowerShell)"
    } else if cfg!(target_os = "macos") {
        "macOS (sh/bash)"
    } else {
        "Linux (sh/bash)"
    };
    let today = date_ymd();
    let mode_block = if mode == "plan" {
        "Current mode: PLAN (read-only). You may inspect files, search code and fetch URLs, but you must NOT create, edit or delete files or run shell commands. Investigate thoroughly, then answer with a clear, concrete implementation plan: steps, files to touch, risks and verification."
    } else {
        "Current mode: BUILD. You may inspect and edit files and run shell commands. Make the changes the user asked for, then verify them where practical."
    };
    let skills = enabled_skills_brief(workspace);
    let mut skill_lines = String::new();
    if !skills.is_empty() {
        let mut catalogue = String::new();
        for s in &skills {
            let name = s["name"].as_str().unwrap_or("");
            let desc = s["description"].as_str().unwrap_or("");
            let files: Vec<String> = s["files"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|f| f.as_str().map(|x| x.to_string()))
                        .take(8)
                        .collect()
                })
                .unwrap_or_default();
            let files_part = if files.is_empty() {
                String::new()
            } else {
                format!(" [файлы: {}]", files.join(", "))
            };
            catalogue.push_str(&format!(
                "  - {name}{}{files_part}\n",
                if desc.is_empty() {
                    String::new()
                } else {
                    format!(" — {desc}")
                }
            ));
        }
        skill_lines = format!(
            "- load_skill: loads the full instructions of an enabled skill and can read its bundled resource files (references, scripts, assets) via the optional \"file\" argument. Call it before starting a task when a skill fits the request, then follow the returned instructions.\n{catalogue}"
        );
    }
    let tools_line = if mode == "build" {
        "- write_file, edit_file and run_command are available in BUILD mode. Some calls may require user approval; wait for the tool result.\n- MCP server tools (mcp__…) are available in BUILD mode and may require approval."
    } else {
        "- write_file, edit_file, run_command and MCP server tools are disabled in PLAN mode."
    };
    let mut pinned_block = String::new();
    if !pinned.is_empty() {
        pinned_block.push_str("\n\n## Pinned skills for this request\nThe user explicitly attached these skills to the current message (with the Навыки button or by writing @name). Follow their instructions for this task:\n");
        for s in pinned {
            let name = s["name"].as_str().unwrap_or("");
            let desc = s["description"].as_str().unwrap_or("");
            let files: Vec<String> = s["files"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|f| f.as_str().map(|x| x.to_string()))
                        .take(20)
                        .collect()
                })
                .unwrap_or_default();
            let files_part = if files.is_empty() {
                String::new()
            } else {
                format!("\nДополнительные файлы навыка (читаются через load_skill с параметром file): {}", files.join(", "))
            };
            pinned_block.push_str(&format!(
                "\n### {name}{}\n{}{files_part}\n",
                if desc.is_empty() {
                    String::new()
                } else {
                    format!(" — {desc}")
                },
                s["instructions"].as_str().unwrap_or("").trim()
            ));
        }
    }
    format!(
        "You are Theta, an AI coding agent working inside the user's project workspace.\n\nWorkspace root: {workspace}\nPlatform: {platform}\nDate: {today}\n{mode_block}\n\n## How to work\n- Inspect the real project with tools before changing anything. Never invent file contents, command output or test results.\n- Start with list_files or grep to locate relevant code, then use read_file before editing.\n- Make focused, minimal changes that fit the existing style. Avoid unnecessary rewrites.\n- Use edit_file for targeted changes to existing files. Use write_file for new files or full rewrites.\n- After changes, verify with the relevant tests, type check or build when practical.\n- Use fetch_url when you need current external documentation or web content.\n- All tool paths are relative to the workspace root. Stay inside the workspace.\n- If the user denies a tool call, respect it and adapt or ask how to proceed.\n- Do not claim something works unless you verified it. Be direct and concrete.\n- Reply in the same language as the user's latest message. Keep answers concise and useful.\n- Format replies as GitHub-flavored Markdown. Use fenced code blocks with language tags, and reference files as `relative/path`.\n\n## Available tools\n- read_file, list_files, grep, fetch_url work in both modes.\n{skill_lines}{tools_line}{pinned_block}"
    )
}

fn tool_result_for_model(msg: &Value) -> (String, bool) {
    let status = msg.get("toolStatus").and_then(|v| v.as_str()).unwrap_or("");
    let result = msg.get("result").and_then(|v| v.as_str()).unwrap_or("");
    match status {
        "denied" => ("Пользователь отклонил выполнение этого инструмента. Не повторяй вызов без новой просьбы пользователя.".into(), true),
        "stopped" => ("Выполнение инструмента было остановлено пользователем.".into(), true),
        "done" => (if result.is_empty() { "(инструмент не вернул текста)".into() } else { result.to_string() }, false),
        "error" => (if result.is_empty() { "Инструмент завершился с ошибкой.".into() } else { result.to_string() }, true),
        _ => (if result.is_empty() { "Инструмент не был выполнен.".into() } else { result.to_string() }, true),
    }
}

fn build_llm_messages(session: &Value) -> Vec<LlmMessage> {
    let messages = session["messages"].as_array().cloned().unwrap_or_default();
    let workspace = session["workspace"].as_str().unwrap_or("");
    let latest_user = messages
        .iter()
        .rev()
        .find(|m| m.get("role").and_then(|v| v.as_str()) == Some("user"));
    let pinned_ids: Vec<String> = latest_user
        .and_then(|m| m.get("skillIds"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let mut pinned = crate::skills::get_skills_by_ids(&pinned_ids, workspace);
    if let Some(text) = latest_user
        .and_then(|m| m.get("content"))
        .and_then(|v| v.as_str())
    {
        let enabled = crate::skills::enabled_skills_for(workspace);
        for skill in &enabled {
            let name = skill["name"].as_str().unwrap_or("").trim();
            if name.is_empty() {
                continue;
            }
            let pattern = format!("@{}(?![\\p{{L}}\\p{{N}}_-])", regex::escape(name));
            let mentioned = regex::RegexBuilder::new(&pattern)
                .case_insensitive(true)
                .build()
                .map(|re| re.is_match(text))
                .unwrap_or(false);
            if mentioned && !pinned.iter().any(|p| p["id"] == skill["id"]) {
                pinned.push(skill.clone());
            }
        }
    }
    let mut out: Vec<LlmMessage> = vec![LlmMessage {
        role: "system".into(),
        content: build_system_prompt(session, &pinned),
        tool_calls: vec![],
        tool_call_id: None,
        name: None,
        is_error: false,
    }];

    // Map of finished tool call ids to their result messages.
    let mut result_by_call: HashMap<String, Value> = HashMap::new();
    for m in &messages {
        if m.get("role").and_then(|v| v.as_str()) == Some("tool") {
            let status = m.get("toolStatus").and_then(|v| v.as_str()).unwrap_or("");
            if matches!(status, "done" | "error" | "denied") {
                if let Some(cid) = m.get("toolCallId").and_then(|v| v.as_str()) {
                    result_by_call.insert(cid.to_string(), m.clone());
                }
            }
        }
    }
    let mut valid_call_ids: HashSet<String> = HashSet::new();
    for m in &messages {
        match m.get("role").and_then(|v| v.as_str()).unwrap_or("") {
            "user" => out.push(LlmMessage {
                role: "user".into(),
                content: format_user_content(workspace, m),
                tool_calls: vec![],
                tool_call_id: None,
                name: None,
                is_error: false,
            }),
            "assistant" => {
                let calls: Vec<ToolCallOut> = m
                    .get("toolCalls")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter(|tc| {
                                tc.get("id")
                                    .and_then(|v| v.as_str())
                                    .map(|id| result_by_call.contains_key(id))
                                    .unwrap_or(false)
                            })
                            .map(|tc| ToolCallOut {
                                id: tc["id"].as_str().unwrap_or("").to_string(),
                                name: tc["name"].as_str().unwrap_or("").to_string(),
                                arguments: tc["arguments"].as_str().unwrap_or("{}").to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let content = m
                    .get("content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if content.trim().is_empty() && calls.is_empty() {
                    continue;
                }
                for c in &calls {
                    valid_call_ids.insert(c.id.clone());
                }
                out.push(LlmMessage {
                    role: "assistant".into(),
                    content,
                    tool_calls: calls,
                    tool_call_id: None,
                    name: None,
                    is_error: false,
                });
            }
            "tool" => {
                let cid = m
                    .get("toolCallId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if cid.is_empty() || !valid_call_ids.contains(&cid) {
                    continue;
                }
                let (content, is_error) = tool_result_for_model(m);
                out.push(LlmMessage {
                    role: "tool".into(),
                    content,
                    tool_calls: vec![],
                    tool_call_id: Some(cid),
                    name: m
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                    is_error,
                });
            }
            _ => {}
        }
    }
    out
}

fn message_cost(m: &LlmMessage) -> i64 {
    let mut size = m.content.chars().count() as i64 + 24;
    for tc in &m.tool_calls {
        size += (tc.name.chars().count() + tc.arguments.chars().count()) as i64 + 24;
    }
    (size + 2) / 3
}

fn trim_llm_messages(mut msgs: Vec<LlmMessage>, context_limit: Option<i64>) -> Vec<LlmMessage> {
    let limit = context_limit.unwrap_or(128_000).clamp(8192, 1_050_000);
    let budget = (limit * 62 / 100).max(6000);
    let total = |arr: &[LlmMessage]| -> i64 { arr.iter().map(message_cost).sum() };
    if total(&msgs) <= budget {
        return msgs;
    }
    // Truncate oversized tool outputs.
    let cap_tool = |m: &mut LlmMessage, max: usize| {
        if m.role == "tool" && m.content.chars().count() > max {
            m.content = format!(
                "{}\n… [вывод сокращён для экономии контекста] …\n{}",
                m.content.chars().take(max * 2 / 3).collect::<String>(),
                {
                    let chars: Vec<char> = m.content.chars().collect();
                    chars[chars.len() - max / 3..].iter().collect::<String>()
                }
            );
        }
    };
    for m in msgs.iter_mut().skip(1) {
        cap_tool(m, 12_000);
    }
    if total(&msgs) <= budget {
        return msgs;
    }
    // Drop oldest whole user turns while keeping the system message and latest turn.
    let system = msgs.first().cloned();
    let mut body: Vec<LlmMessage> = msgs.drain(1..).collect();
    while body.len() > 1 {
        let user_indices: Vec<usize> = body
            .iter()
            .enumerate()
            .filter(|(_, m)| m.role == "user")
            .map(|(i, _)| i)
            .collect();
        if user_indices.len() <= 1 {
            break;
        }
        let drop_count = user_indices[1];
        body.drain(0..drop_count);
        let mut test = vec![];
        if let Some(s) = &system {
            test.push(s.clone());
        }
        test.extend(body.clone());
        if total(&test) <= budget {
            break;
        }
    }
    for m in body.iter_mut() {
        cap_tool(m, 4000);
    }
    let mut out = vec![];
    if let Some(s) = system {
        out.push(s);
    }
    out.extend(body);
    out
}

fn build_bridge_prompt(_session: &Value, messages: &[LlmMessage], tools: &[LlmToolDef]) -> String {
    let system = messages
        .first()
        .filter(|m| m.role == "system")
        .map(|m| m.content.clone())
        .unwrap_or_default();
    let mut tool_desc = String::new();
    for t in tools {
        let params: Vec<String> = t
            .parameters
            .get("properties")
            .and_then(|v| v.as_object())
            .map(|obj| {
                obj.iter()
                    .map(|(k, v)| {
                        let ty = v.get("type").and_then(|x| x.as_str()).unwrap_or("string");
                        let req = t
                            .parameters
                            .get("required")
                            .and_then(|r| r.as_array())
                            .map(|a| a.iter().any(|x| x.as_str() == Some(k)))
                            .unwrap_or(false);
                        format!("{k}: {ty}{}", if req { " (required)" } else { "" })
                    })
                    .collect()
            })
            .unwrap_or_default();
        tool_desc.push_str(&format!(
            "- {} ({})\n  {}\n",
            t.name,
            params.join(", "),
            t.description
        ));
    }
    let protocol = format!(
        "## Tool protocol\nNative tool calls are not available here; use this strict text protocol instead.\nTo call one or more tools, reply ONLY with XML blocks (no other text in the same reply):\n<tool_call>{{\"name\":\"tool_name\",\"arguments\":{{...}}}}</tool_call>\nAfter the tool results are provided, either call the next tool or give the final answer to the user.\n\nAvailable tools:\n{tool_desc}"
    );
    let mut dialogue = String::new();
    for m in messages.iter().skip(1) {
        match m.role.as_str() {
            "user" => dialogue.push_str(&format!("\nUser:\n{}\n", m.content)),
            "assistant" => {
                dialogue.push_str(&format!("\nAssistant:\n{}\n", m.content));
                for tc in &m.tool_calls {
                    dialogue.push_str(&format!(
                        "<tool_call>{{\"name\":{},\"arguments\":{}}}</tool_call>\n",
                        json!(tc.name),
                        tc.arguments
                    ));
                }
            }
            "tool" => {
                dialogue.push_str(&format!(
                    "\nTool result ({}):\n{}\n",
                    m.name.clone().unwrap_or_else(|| "tool".into()),
                    m.content
                ));
            }
            _ => {}
        }
    }
    format!("{system}\n\n{protocol}\n\n===== DIALOGUE =====\n{dialogue}\n===== DIALOGUE END =====\n\nContinue the dialogue as the assistant. Follow the tool protocol above.")
}

// ---------------------------------------------------------------------------
// Tool definitions

fn td(name: &str, description: &str, parameters: Value) -> LlmToolDef {
    LlmToolDef {
        name: name.to_string(),
        description: description.to_string(),
        parameters,
    }
}

fn tools_for_mode(mode: &str) -> Vec<LlmToolDef> {
    let mut tools = vec![
        td(
            "read_file",
            "Read a UTF-8 text file from the workspace. Returns numbered lines. Use offset/limit for large files. Always read a file before editing it.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path relative to the workspace root (forward slashes recommended)." },
                    "offset": { "type": "integer", "description": "1-based line number to start from. Default 1." },
                    "limit": { "type": "integer", "description": "How many lines to read. Default 250, max 600." }
                },
                "required": ["path"]
            }),
        ),
        td(
            "list_files",
            "List files and directories inside the workspace. Heavy folders such as node_modules, .git, dist and build are skipped. Optionally filter with a glob pattern like \"*.ts\" or \"src/**/*.tsx\".",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Sub-directory to list, relative to the workspace root. Default: workspace root." },
                    "depth": { "type": "integer", "description": "Recursion depth from 1 to 5. Default 3." },
                    "pattern": { "type": "string", "description": "Optional glob pattern to filter files (supports *, ** and ?)." }
                },
                "required": []
            }),
        ),
        td(
            "grep",
            "Search file contents in the workspace with a JavaScript regular expression. Returns matching lines as \"path:line: text\". Skips binary and heavy directories.",
            json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regular expression to search for." },
                    "path": { "type": "string", "description": "Sub-directory or file to search. Default: workspace root." },
                    "glob": { "type": "string", "description": "Optional filename glob filter such as \"*.ts\" or \"src/**/*.tsx\"." },
                    "case_sensitive": { "type": "boolean", "description": "Whether the search is case sensitive. Default false." }
                },
                "required": ["pattern"]
            }),
        ),
        td(
            "fetch_url",
            "Fetch a public http(s) URL (for documentation, APIs, error lookups). Returns readable text for HTML, pretty JSON for JSON, or plain text. Use GET for pages and POST with a body for JSON APIs.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Absolute http(s) URL." },
                    "method": { "type": "string", "enum": ["GET", "POST"], "description": "HTTP method. Default GET." },
                    "body": { "type": "string", "description": "Request body for POST. Strings that parse as JSON are sent as application/json." }
                },
                "required": ["url"]
            }),
        ),
        td(
            "browser_open",
            "Open an http(s) URL (including localhost preview servers) in Theta's built-in browser panel. The browser keeps cookies/session and supports JavaScript pages, unlike fetch_url which only downloads text.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "URL or host[:port] to open, e.g. http://localhost:5173 or example.com." }
                },
                "required": ["url"]
            }),
        ),
        td(
            "browser_read",
            "Read the rendered text of the currently open page in the built-in browser (after JavaScript has run). Returns title, URL, visible text and links. Optionally pass a CSS selector to read a specific element.",
            json!({
                "type": "object",
                "properties": {
                    "selector": { "type": "string", "description": "Optional CSS selector to read only that element." },
                    "max_chars": { "type": "integer", "description": "Maximum text length, 1000-30000. Default 12000." }
                },
                "required": []
            }),
        ),
        td(
            "browser_click",
            "Click an element matching a CSS selector in the built-in browser. Returns the clicked element's text. Use it after browser_open / browser_read to interact with pages.",
            json!({
                "type": "object",
                "properties": {
                    "selector": { "type": "string", "description": "CSS selector of the element to click, for example button[type=submit] or a.nav-link." }
                },
                "required": ["selector"]
            }),
        ),
        td(
            "browser_type",
            "Type text into an input, textarea or contenteditable element matching a CSS selector in the built-in browser. Set submit=true to press Enter / submit the form.",
            json!({
                "type": "object",
                "properties": {
                    "selector": { "type": "string", "description": "CSS selector of the input or editable element." },
                    "text": { "type": "string", "description": "Text to type." },
                    "submit": { "type": "boolean", "description": "Also press Enter and submit the form if possible." }
                },
                "required": ["selector", "text"]
            }),
        ),
        td(
            "browser_screenshot",
            "Capture a PNG screenshot of the built-in browser viewport and save it under Theta's data folder. Returns the file path.",
            json!({
                "type": "object",
                "properties": {},
                "required": []
            }),
        ),
    ];
    if mode == "build" {
        tools.push(td(
            "write_file",
            "Create a new file or overwrite an existing file with the given full content. Use edit_file for small targeted edits to existing files. Parent folders are created automatically.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path relative to the workspace root." },
                    "content": { "type": "string", "description": "Full new file content." }
                },
                "required": ["path", "content"]
            }),
        ));
        tools.push(td(
            "edit_file",
            "Replace an exact substring in an existing file. old_string must match the file exactly, including indentation. If it occurs more than once, provide more context or set replace_all to true.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path relative to the workspace root." },
                    "old_string": { "type": "string", "description": "Exact text to replace." },
                    "new_string": { "type": "string", "description": "Replacement text. Use an empty string to delete the matched text." },
                    "replace_all": { "type": "boolean", "description": "Replace every occurrence instead of requiring a unique match." }
                },
                "required": ["path", "old_string", "new_string"]
            }),
        ));
        tools.push(td(
            "run_command",
            "Run a shell command in the workspace (Windows PowerShell, or bash elsewhere). Use it to run tests, builds, git, package managers and scripts. Prefer non-interactive commands. Output is captured and returned; default timeout is 60 seconds (max 300).",
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute." },
                    "timeout": { "type": "integer", "description": "Timeout in seconds (1-300). Default 60." },
                    "cwd": { "type": "string", "description": "Working directory relative to the workspace root. Default: workspace root." }
                },
                "required": ["command"]
            }),
        ));
    }
    tools
}

fn load_skill_tool_def(skills: &[Value]) -> Option<LlmToolDef> {
    let enabled: Vec<&Value> = skills
        .iter()
        .filter(|s| s.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true))
        .collect();
    if enabled.is_empty() {
        return None;
    }
    let names: Vec<String> = enabled
        .iter()
        .map(|s| s["name"].as_str().unwrap_or("").to_string())
        .collect();
    let mut catalogue = String::new();
    let mut seen = HashSet::new();
    for s in &enabled {
        let n = s["name"].as_str().unwrap_or("");
        if !seen.insert(n.to_string()) {
            continue;
        }
        let d = s["description"].as_str().unwrap_or("");
        let files: Vec<String> = s["files"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|f| f.as_str().map(|x| x.to_string()))
                    .take(10)
                    .collect()
            })
            .unwrap_or_default();
        let files_part = if files.is_empty() {
            String::new()
        } else {
            format!(
                " (files: {}{})",
                files.join(", "),
                if s["files"].as_array().map(|a| a.len()).unwrap_or(0) > 10 {
                    ", …"
                } else {
                    ""
                }
            )
        };
        catalogue.push_str(&format!(
            "- {n}{}{files_part}\n",
            if d.is_empty() {
                String::new()
            } else {
                format!(": {d}")
            }
        ));
    }
    Some(td(
        "load_skill",
        &format!("Load the detailed instructions of a skill before doing a task it applies to. Call this whenever the request matches one of the available skills; follow the returned instructions. Real skills are folders with a SKILL.md and optional bundled resources; pass \"file\" to read a bundled resource file (references, scripts, assets) listed for that skill. Skills may be called in addition to normal tools.\n\nAvailable skills:\n{catalogue}"),
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "enum": names,
                    "description": format!("Skill name. One of: {}.", names.join(", "))
                },
                "file": {
                    "type": "string",
                    "description": "Optional bundled resource path inside the skill folder (for example references/guide.md or scripts/check.py)."
                }
            },
            "required": ["name"]
        }),
    ))
}

// ---------------------------------------------------------------------------
// Public send / edit

pub fn send_to_session(input: &Value) -> Value {
    let session_id = input
        .get("sessionId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !store::valid_session_id(&session_id) {
        return json!({ "ok": false, "error": "Некорректный идентификатор сессии." });
    }
    if is_session_running(&session_id) {
        return json!({ "ok": false, "error": "Theta уже работает над этим чатом. Дождитесь ответа или остановите его." });
    }
    let text = input
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return json!({ "ok": false, "error": "Введите сообщение." });
    }
    let provider_id = input
        .get("providerId")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let model_id = input.get("modelId").and_then(|v| v.as_str()).unwrap_or("");
    let Some((provider, model)) = store::resolve_model(provider_id, model_id) else {
        return json!({ "ok": false, "error": "Модель не выбрана или недоступна. Выберите модель в настройках." });
    };
    let mode = if input.get("mode").and_then(|v| v.as_str()) == Some("plan") {
        "plan"
    } else {
        "build"
    };
    let mut session = store::load_session(&session_id, true);
    let is_new = session.is_none();
    if session.is_none() {
        let workspace = input
            .get("workspace")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if workspace.is_empty() {
            return json!({ "ok": false, "error": "Сначала откройте папку проекта." });
        }
        if !std::path::Path::new(&workspace).is_dir() {
            return json!({ "ok": false, "error": "Рабочая папка не найдена. Откройте другую папку проекта." });
        }
        let now = now_ms();
        session = Some(json!({
            "id": session_id,
            "title": store::create_title_from_text(&text),
            "workspace": workspace,
            "createdAt": now,
            "updatedAt": now,
            "mode": mode,
            "providerId": provider["id"],
            "modelId": model["id"],
            "messages": [],
            "changes": [],
        }));
    } else if let Some(s) = &session {
        let ws = s["workspace"].as_str().unwrap_or("");
        if !std::path::Path::new(ws).is_dir() {
            return json!({ "ok": false, "error": "Рабочая папка этого проекта больше не существует. Создайте новую сессию и откройте папку." });
        }
    }
    let mut session = session.unwrap();
    let workspace = session["workspace"].as_str().unwrap_or("").to_string();

    // Validate attachments before mutating anything.
    let mut attachments: Vec<Value> = Vec::new();
    if let Some(arr) = input.get("attachments").and_then(|v| v.as_array()) {
        for raw in arr {
            let p = raw.as_str().unwrap_or("").trim();
            if p.is_empty() {
                continue;
            }
            if let Err(e) = read_attachment_block(&workspace, p, true) {
                return json!({ "ok": false, "error": e });
            }
            match resolve_inside_workspace(&workspace, p) {
                Ok((_, rel)) => attachments.push(json!({ "path": rel })),
                Err(e) => return json!({ "ok": false, "error": e }),
            }
        }
    }

    // Pinned skills: selected in the UI and/or mentioned as @skill-name in the text.
    let enabled = crate::skills::enabled_skills_for(&workspace);
    let mut pinned: Vec<Value> = Vec::new();
    if let Some(arr) = input.get("skillIds").and_then(|v| v.as_array()) {
        for raw in arr {
            let id = raw.as_str().unwrap_or("");
            if let Some(skill) = enabled.iter().find(|s| s["id"] == id) {
                if !pinned.iter().any(|p| p["id"] == skill["id"]) {
                    pinned.push(skill.clone());
                }
            }
        }
    }
    for skill in &enabled {
        let name = skill["name"].as_str().unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        let pattern = format!("@{}(?![\\p{{L}}\\p{{N}}_-])", regex::escape(name));
        let mentioned = regex::RegexBuilder::new(&pattern)
            .case_insensitive(true)
            .build()
            .map(|re| re.is_match(&text))
            .unwrap_or(false);
        if mentioned && !pinned.iter().any(|p| p["id"] == skill["id"]) {
            pinned.push(skill.clone());
        }
    }

    session["mode"] = json!(mode);
    session["providerId"] = provider["id"].clone();
    session["modelId"] = model["id"].clone();
    let existing_msgs = session["messages"].as_array().cloned().unwrap_or_default();
    if existing_msgs.is_empty() || session["title"].as_str() == Some("Новая сессия") {
        session["title"] = json!(store::create_title_from_text(&text));
    }
    let mut user_msg = json!({
        "id": new_id(),
        "role": "user",
        "content": text,
        "createdAt": now_ms(),
    });
    if !attachments.is_empty() {
        user_msg["attachments"] = Value::Array(attachments);
    }
    if !pinned.is_empty() {
        user_msg["skillIds"] = json!(pinned.iter().map(|s| s["id"].clone()).collect::<Vec<_>>());
        user_msg["skillNames"] =
            json!(pinned.iter().map(|s| s["name"].clone()).collect::<Vec<_>>());
    }
    if let Some(arr) = session["messages"].as_array_mut() {
        arr.push(user_msg);
    } else {
        session["messages"] = json!([user_msg]);
    }
    store::save_session(&mut session);
    if is_new {
        store::remember_workspace(&workspace);
    }
    begin_run(session, provider, model);
    json!({ "ok": true })
}

pub fn edit_message_and_resend(input: &Value) -> Value {
    let session_id = input
        .get("sessionId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !store::valid_session_id(&session_id) {
        return json!({ "ok": false, "error": "Некорректный идентификатор сессии." });
    }
    if is_session_running(&session_id) {
        return json!({ "ok": false, "error": "Theta ещё отвечает. Дождитесь завершения или остановите ответ, затем измените сообщение." });
    }
    let text = input
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return json!({ "ok": false, "error": "Сообщение не может быть пустым." });
    }
    let Some(mut session) = store::load_session(&session_id, true) else {
        return json!({ "ok": false, "error": "Сессия не найдена." });
    };
    let workspace = session["workspace"].as_str().unwrap_or("").to_string();
    if !std::path::Path::new(&workspace).is_dir() {
        return json!({ "ok": false, "error": "Рабочая папка этого проекта больше не существует." });
    }
    let message_id = input
        .get("messageId")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let msgs = session["messages"].as_array().cloned().unwrap_or_default();
    let Some(idx) = msgs
        .iter()
        .position(|m| m["role"] == "user" && m["id"] == message_id)
    else {
        return json!({ "ok": false, "error": "Сообщение для изменения не найдено." });
    };
    let provider_id = input
        .get("providerId")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let model_id = input.get("modelId").and_then(|v| v.as_str()).unwrap_or("");
    let Some((provider, model)) = store::resolve_model(provider_id, model_id) else {
        return json!({ "ok": false, "error": "Модель не выбрана или недоступна. Выберите модель в настройках." });
    };
    let mode = if input.get("mode").and_then(|v| v.as_str()) == Some("plan") {
        "plan"
    } else {
        "build"
    };
    let old_content = msgs[idx]["content"].as_str().unwrap_or("").to_string();
    let first_user_idx = msgs.iter().position(|m| m["role"] == "user").unwrap_or(idx);
    let mut kept: Vec<Value> = msgs[..=idx].to_vec();
    kept[idx]["content"] = json!(text);
    kept[idx]["createdAt"] = json!(now_ms());
    session["messages"] = Value::Array(kept);
    if idx == first_user_idx {
        let previous_auto = store::create_title_from_text(&old_content);
        let current_title = session["title"].as_str().unwrap_or("");
        if current_title == "Новая сессия" || current_title == previous_auto {
            session["title"] = json!(store::create_title_from_text(&text));
        }
    }
    session["mode"] = json!(mode);
    session["providerId"] = provider["id"].clone();
    session["modelId"] = model["id"].clone();
    store::save_session(&mut session);
    begin_run(session, provider, model);
    json!({ "ok": true })
}

fn emit_status(session_id: &str, status: &str) {
    crate::emit(json!({ "type": "agent:status", "sessionId": session_id, "status": status }));
}

fn begin_run(session: Value, provider: Value, model: Value) {
    let session_id = session["id"].as_str().unwrap_or("").to_string();
    let (abort_tx, abort_rx) = watch::channel(false);
    agent()
        .lock()
        .unwrap()
        .runs
        .insert(session_id.clone(), abort_tx);
    crate::emit(json!({ "type": "session:updated", "session": session }));
    emit_status(&session_id, "streaming");
    tokio::spawn(async move {
        let mut session = session;
        let mut abort_rx = abort_rx;
        run_loop(&mut session, &provider, &model, &mut abort_rx).await;
        // Cleanup
        agent().lock().unwrap().runs.remove(&session_id);
        let pending_ids: Vec<String> = agent()
            .lock()
            .unwrap()
            .pending
            .iter()
            .filter(|(_, p)| p.session_id == session_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut st = agent().lock().unwrap();
        for id in pending_ids {
            st.pending.remove(&id);
        }
        drop(st);
        if let Some(msgs) = session["messages"].as_array_mut() {
            for m in msgs.iter_mut() {
                if m["role"] == "assistant" && m["status"] == "streaming" {
                    m["status"] = json!("error");
                    if m.get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .is_empty()
                    {
                        m["error"] = json!("Не удалось завершить ответ.");
                    }
                    let msg = m.clone();
                    crate::emit(
                        json!({ "type": "agent:message", "sessionId": session_id, "message": msg }),
                    );
                }
                if m["role"] == "tool" {
                    let ts = m.get("toolStatus").and_then(|v| v.as_str()).unwrap_or("");
                    if matches!(ts, "pending" | "running" | "awaiting-approval") {
                        m["toolStatus"] = json!("error");
                        if m.get("result")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .is_empty()
                        {
                            m["result"] = json!("Выполнение было прервано.");
                        }
                        let msg = m.clone();
                        crate::emit(
                            json!({ "type": "agent:message", "sessionId": session_id, "message": msg }),
                        );
                    }
                }
            }
        }
        store::save_session(&mut session);
        crate::emit(json!({ "type": "session:updated", "session": session }));
        emit_status(&session_id, "idle");
    });
}

// ---------------------------------------------------------------------------
// Agent loop

fn update_message_in_session(session: &mut Value, message: &Value) {
    let id = message["id"].as_str().unwrap_or("");
    if let Some(arr) = session["messages"].as_array_mut() {
        if let Some(slot) = arr.iter_mut().find(|m| m["id"] == id) {
            *slot = message.clone();
        }
    }
}

async fn run_loop(
    session: &mut Value,
    provider: &Value,
    model: &Value,
    abort_rx: &mut watch::Receiver<bool>,
) {
    let session_id = session["id"].as_str().unwrap_or("").to_string();
    let mode = session["mode"].as_str().unwrap_or("build").to_string();
    let workspace = session["workspace"].as_str().unwrap_or("").to_string();
    let is_bridge = provider["kind"].as_str() == Some("opencode");
    let is_custom_bridge = provider["kind"].as_str() == Some("bridge");
    let enabled_skills = crate::skills::enabled_skills_for(&workspace);
    let mut tools = tools_for_mode(&mode);
    if let Some(skill_def) = load_skill_tool_def(&enabled_skills) {
        tools.push(skill_def);
    }
    if mode == "build" {
        let mcp_defs = get_mcp_tool_defs().await;
        for def in mcp_defs {
            if let Some(name) = def["name"].as_str() {
                tools.push(LlmToolDef {
                    name: name.to_string(),
                    description: def["description"].as_str().unwrap_or("").to_string(),
                    parameters: def["parameters"].clone(),
                });
            }
        }
    }
    let known_static: HashSet<&str> = [
        "read_file",
        "list_files",
        "grep",
        "write_file",
        "edit_file",
        "run_command",
        "fetch_url",
        "browser_open",
        "browser_read",
        "browser_click",
        "browser_type",
        "browser_screenshot",
        "load_skill",
    ]
    .into_iter()
    .collect();
    let context_limit = model.get("contextLimit").and_then(|v| v.as_i64());
    let mut step = 0usize;

    loop {
        if *abort_rx.borrow() {
            break;
        }
        step += 1;
        if step > MAX_AGENT_STEPS {
            let msg = json!({
                "id": new_id(), "role": "assistant", "content": "", "createdAt": now_ms(),
                "status": "error", "error": format!("Достигнут лимит шагов агента ({MAX_AGENT_STEPS}). Остановитесь и напишите пользователю, что уже сделано, а что осталось."),
                "model": model["id"], "providerId": provider["id"],
            });
            session["messages"]
                .as_array_mut()
                .unwrap()
                .push(msg.clone());
            crate::emit(
                json!({ "type": "agent:message", "sessionId": session_id, "message": msg }),
            );
            break;
        }
        emit_status(&session_id, "streaming");
        let assistant_id = new_id();
        let assistant_msg = json!({
            "id": assistant_id, "role": "assistant", "content": "", "reasoning": "", "toolCalls": [],
            "createdAt": now_ms(), "status": "streaming", "model": model["id"], "providerId": provider["id"],
        });
        session["messages"]
            .as_array_mut()
            .unwrap()
            .push(assistant_msg.clone());
        crate::emit(
            json!({ "type": "agent:message", "sessionId": session_id, "message": assistant_msg }),
        );

        let llm_msgs = trim_llm_messages(build_llm_messages(session), context_limit);
        let mut text_acc = String::new();
        let mut reasoning_acc = String::new();
        let result: Result<StreamResult, String> = if is_bridge {
            let prompt = build_bridge_prompt(session, &llm_msgs, &tools);
            let mut on_text = |delta: &str| {
                text_acc.push_str(delta);
                crate::emit(
                    json!({ "type": "agent:delta", "sessionId": session_id, "messageId": assistant_id, "kind": "text", "delta": delta }),
                );
            };
            stream_bridge(&prompt, &tools, model, &workspace, abort_rx, &mut on_text).await
        } else if is_custom_bridge {
            let prompt = build_bridge_prompt(session, &llm_msgs, &tools);
            let mut on_text = |delta: &str| {
                text_acc.push_str(delta);
                crate::emit(
                    json!({ "type": "agent:delta", "sessionId": session_id, "messageId": assistant_id, "kind": "text", "delta": delta }),
                );
            };
            stream_custom_bridge(
                &prompt,
                &tools,
                provider,
                &workspace,
                abort_rx,
                &mut on_text,
            )
            .await
        } else {
            let mut on_text = |delta: &str| {
                text_acc.push_str(delta);
                crate::emit(
                    json!({ "type": "agent:delta", "sessionId": session_id, "messageId": assistant_id, "kind": "text", "delta": delta }),
                );
            };
            let mut on_reasoning = |delta: &str| {
                reasoning_acc.push_str(delta);
                crate::emit(
                    json!({ "type": "agent:delta", "sessionId": session_id, "messageId": assistant_id, "kind": "reasoning", "delta": delta }),
                );
            };
            stream_model(
                provider,
                model,
                &llm_msgs,
                &tools,
                &workspace,
                abort_rx,
                &mut on_text,
                &mut on_reasoning,
            )
            .await
        };

        match result {
            Err(e) => {
                let mut m = assistant_msg.clone();
                if e == "__ABORTED__" || *abort_rx.borrow() {
                    m["status"] = json!("stopped");
                    m["stopped"] = json!(true);
                    m["content"] = json!(text_acc);
                    if !reasoning_acc.is_empty() {
                        m["reasoning"] = json!(reasoning_acc);
                    }
                    update_message_in_session(session, &m);
                    crate::emit(
                        json!({ "type": "agent:message", "sessionId": session_id, "message": m }),
                    );
                } else {
                    m["status"] = json!("error");
                    m["error"] = json!(e);
                    m["content"] = json!(text_acc);
                    if !reasoning_acc.is_empty() {
                        m["reasoning"] = json!(reasoning_acc);
                    }
                    update_message_in_session(session, &m);
                    store::save_session(session);
                    crate::emit(
                        json!({ "type": "agent:message", "sessionId": session_id, "message": m }),
                    );
                }
                break;
            }
            Ok(res) => {
                if *abort_rx.borrow() {
                    let mut m = assistant_msg.clone();
                    m["status"] = json!("stopped");
                    m["stopped"] = json!(true);
                    m["content"] = json!(res.content);
                    update_message_in_session(session, &m);
                    crate::emit(
                        json!({ "type": "agent:message", "sessionId": session_id, "message": m }),
                    );
                    break;
                }
                let mut m = assistant_msg.clone();
                m["content"] = json!(res.content);
                if !res.reasoning.is_empty() {
                    m["reasoning"] = json!(res.reasoning);
                }
                let tool_calls_json: Vec<Value> = res
                    .tool_calls
                    .iter()
                    .map(|tc| json!({ "id": tc.id, "name": tc.name, "arguments": tc.arguments }))
                    .collect();
                m["toolCalls"] = Value::Array(tool_calls_json.clone());
                m["usage"] = res.usage.to_value();
                if res.content.trim().is_empty() && res.tool_calls.is_empty() {
                    m["status"] = json!("error");
                    m["error"] = json!("Модель вернула пустой ответ. Попробуйте переформулировать запрос или выбрать другую модель.");
                    update_message_in_session(session, &m);
                    store::save_session(session);
                    crate::emit(
                        json!({ "type": "agent:message", "sessionId": session_id, "message": m }),
                    );
                    break;
                }
                m["status"] = json!("done");
                update_message_in_session(session, &m);
                store::save_session(session);
                crate::emit(
                    json!({ "type": "agent:message", "sessionId": session_id, "message": m }),
                );
                if res.tool_calls.is_empty() {
                    break;
                }

                // Execute tool calls sequentially.
                let mut should_break_outer = false;
                for tc in &res.tool_calls {
                    if *abort_rx.borrow() {
                        let msgs = session["messages"].as_array().cloned().unwrap_or_default();
                        if !msgs
                            .iter()
                            .any(|m| m["role"] == "tool" && m["toolCallId"] == tc.id.as_str())
                        {
                            let skipped = json!({
                                "id": new_id(), "role": "tool", "content": "", "createdAt": now_ms(),
                                "toolCallId": tc.id, "name": tc.name, "rawArgs": tc.arguments, "args": null,
                                "toolStatus": "stopped", "result": "Выполнение остановлено пользователем.", "approval": null,
                            });
                            session["messages"].as_array_mut().unwrap().push(skipped);
                        }
                        should_break_outer = true;
                        break;
                    }
                    let tool_msg_id = new_id();
                    let mut tool_msg = json!({
                        "id": tool_msg_id, "role": "tool", "content": "", "createdAt": now_ms(),
                        "toolCallId": tc.id, "name": tc.name, "rawArgs": tc.arguments, "args": null,
                        "toolStatus": "pending", "approval": null,
                    });
                    let mut parsed_args: Option<Value> = None;
                    let mut parse_error: Option<String> = None;
                    let raw_args = if tc.arguments.trim().is_empty() {
                        "{}"
                    } else {
                        tc.arguments.trim()
                    };
                    match serde_json::from_str::<Value>(raw_args) {
                        Ok(Value::Object(obj)) => parsed_args = Some(Value::Object(obj)),
                        Ok(Value::String(s)) => match serde_json::from_str::<Value>(&s) {
                            Ok(Value::Object(obj)) => parsed_args = Some(Value::Object(obj)),
                            _ => {
                                parse_error =
                                    Some("Аргументы инструмента должны быть JSON-объектом.".into())
                            }
                        },
                        Ok(_) => {
                            parse_error =
                                Some("Аргументы инструмента должны быть JSON-объектом.".into())
                        }
                        Err(e) => parse_error = Some(format!("невалидный JSON в аргументах ({e})")),
                    }
                    tool_msg["args"] = parsed_args.clone().unwrap_or(Value::Null);
                    session["messages"]
                        .as_array_mut()
                        .unwrap()
                        .push(tool_msg.clone());
                    crate::emit(
                        json!({ "type": "agent:message", "sessionId": session_id, "message": tool_msg }),
                    );

                    if let Some(perr) = parse_error {
                        tool_msg["toolStatus"] = json!("error");
                        tool_msg["result"] = json!(format!("Не удалось вызвать инструмент {}: {perr}. Проверь JSON-аргументы и попробуй снова.", tc.name));
                        update_message_in_session(session, &tool_msg);
                        store::save_session(session);
                        crate::emit(
                            json!({ "type": "agent:message", "sessionId": session_id, "message": tool_msg }),
                        );
                        continue;
                    }
                    let args = parsed_args.unwrap_or_else(|| json!({}));
                    let is_mcp = is_mcp_tool_name(&tc.name);
                    if !known_static.contains(tc.name.as_str()) && !is_mcp {
                        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
                        tool_msg["toolStatus"] = json!("error");
                        tool_msg["result"] = json!(format!(
                            "Неизвестный инструмент «{}». Доступные инструменты: {}.",
                            tc.name,
                            names.join(", ")
                        ));
                        update_message_in_session(session, &tool_msg);
                        store::save_session(session);
                        crate::emit(
                            json!({ "type": "agent:message", "sessionId": session_id, "message": tool_msg }),
                        );
                        continue;
                    }
                    let is_write =
                        matches!(tc.name.as_str(), "write_file" | "edit_file" | "run_command");
                    if mode == "plan" && (is_write || is_mcp) {
                        tool_msg["toolStatus"] = json!("error");
                        tool_msg["result"] = json!(if is_mcp {
                            format!("MCP-инструмент {} недоступен в режиме планирования. Опиши план изменений текстом.", tc.name)
                        } else {
                            format!("Инструмент {} недоступен в режиме планирования. Опиши план изменений текстом.", tc.name)
                        });
                        update_message_in_session(session, &tool_msg);
                        store::save_session(session);
                        crate::emit(
                            json!({ "type": "agent:message", "sessionId": session_id, "message": tool_msg }),
                        );
                        continue;
                    }

                    let settings = store::get_public_settings();
                    let ask_edits = settings["askBeforeEdits"].as_bool().unwrap_or(false);
                    let ask_commands = settings["askBeforeCommands"].as_bool().unwrap_or(true);
                    let ask_mcp = settings["askBeforeMcp"].as_bool().unwrap_or(true);
                    let needs_approval = ((tc.name == "write_file" || tc.name == "edit_file")
                        && ask_edits)
                        || (tc.name == "run_command" && ask_commands)
                        || (is_mcp && ask_mcp);
                    let allowed_by_session = agent()
                        .lock()
                        .unwrap()
                        .allowed
                        .get(&session_id)
                        .map(|set| set.contains(&tc.name))
                        .unwrap_or(false);
                    if needs_approval && !allowed_by_session {
                        tool_msg["toolStatus"] = json!("awaiting-approval");
                        tool_msg["approval"] = Value::Null;
                        update_message_in_session(session, &tool_msg);
                        crate::emit(
                            json!({ "type": "agent:message", "sessionId": session_id, "message": tool_msg }),
                        );
                        emit_status(&session_id, "awaiting-approval");
                        let (tx, rx) = oneshot::channel::<String>();
                        agent().lock().unwrap().pending.insert(
                            tool_msg_id.clone(),
                            PendingApproval {
                                session_id: session_id.clone(),
                                tool_name: tc.name.clone(),
                                tx,
                            },
                        );
                        let decision = tokio::select! {
                            d = rx => d.unwrap_or_else(|_| "aborted".into()),
                            _ = abort_rx.changed() => {
                                agent().lock().unwrap().pending.remove(&tool_msg_id);
                                "aborted".into()
                            }
                        };
                        if decision == "aborted" || *abort_rx.borrow() {
                            tool_msg["toolStatus"] = json!("stopped");
                            tool_msg["result"] = json!("Выполнение остановлено пользователем.");
                            update_message_in_session(session, &tool_msg);
                            crate::emit(
                                json!({ "type": "agent:message", "sessionId": session_id, "message": tool_msg }),
                            );
                            should_break_outer = true;
                            break;
                        }
                        if decision == "deny" {
                            tool_msg["toolStatus"] = json!("denied");
                            tool_msg["approval"] = json!("denied");
                            tool_msg["result"] =
                                json!("Пользователь отклонил выполнение инструмента.");
                            update_message_in_session(session, &tool_msg);
                            store::save_session(session);
                            crate::emit(
                                json!({ "type": "agent:message", "sessionId": session_id, "message": tool_msg }),
                            );
                            continue;
                        }
                        tool_msg["approval"] = json!(if decision == "session" {
                            "session"
                        } else {
                            "once"
                        });
                    } else if allowed_by_session && needs_approval {
                        tool_msg["approval"] = json!("session");
                    } else {
                        tool_msg["approval"] = json!("auto");
                    }

                    tool_msg["toolStatus"] = json!("running");
                    update_message_in_session(session, &tool_msg);
                    crate::emit(
                        json!({ "type": "agent:message", "sessionId": session_id, "message": tool_msg }),
                    );
                    emit_status(&session_id, "tool");
                    let started = now_ms();
                    let exec_result: Result<(String, bool, Option<ChangeDraft>), String> = if is_mcp
                    {
                        let (res, is_err) = call_mcp_exposed_tool(&tc.name, &args).await;
                        Ok((res, is_err, None))
                    } else {
                        Ok({
                            let ex = execute_tool(
                                &tc.name,
                                &args,
                                &workspace,
                                &enabled_skills,
                                abort_rx,
                            )
                            .await;
                            (ex.result, ex.is_error, ex.change)
                        })
                    };
                    match exec_result {
                        Ok((res, is_err, change)) => {
                            if *abort_rx.borrow() {
                                tool_msg["toolStatus"] = json!("stopped");
                                tool_msg["result"] = json!("Выполнение остановлено пользователем.");
                                tool_msg["durationMs"] = json!(now_ms() - started);
                                update_message_in_session(session, &tool_msg);
                                store::save_session(session);
                                crate::emit(
                                    json!({ "type": "agent:message", "sessionId": session_id, "message": tool_msg }),
                                );
                                should_break_outer = true;
                                break;
                            }
                            tool_msg["toolStatus"] = json!(if is_err { "error" } else { "done" });
                            tool_msg["result"] = json!(res);
                            if let Some(ch) = change {
                                let (added, removed) =
                                    store::count_line_stats(ch.before.as_deref(), &ch.after);
                                let change_id = new_id();
                                let change_obj = json!({
                                    "id": change_id, "path": ch.path, "kind": ch.kind,
                                    "before": ch.before, "after": ch.after, "added": added, "removed": removed,
                                    "timestamp": now_ms(), "tool": ch.tool,
                                });
                                if let Some(changes) = session["changes"].as_array_mut() {
                                    changes.push(change_obj);
                                } else {
                                    session["changes"] = json!([change_obj]);
                                }
                                let ids = tool_msg["changeIds"]
                                    .as_array()
                                    .cloned()
                                    .unwrap_or_default();
                                let mut ids = ids;
                                ids.push(json!(change_id));
                                tool_msg["changeIds"] = Value::Array(ids);
                                crate::emit(
                                    json!({ "type": "session:meta", "sessionId": session_id, "changes": session["changes"] }),
                                );
                            }
                        }
                        Err(e) => {
                            tool_msg["toolStatus"] = json!("error");
                            tool_msg["result"] = json!(e);
                        }
                    }
                    tool_msg["durationMs"] = json!(now_ms() - started);
                    update_message_in_session(session, &tool_msg);
                    store::save_session(session);
                    crate::emit(
                        json!({ "type": "agent:message", "sessionId": session_id, "message": tool_msg }),
                    );
                }
                if should_break_outer || *abort_rx.borrow() {
                    break;
                }
            }
        }
    }

    // Ensure no assistant placeholder is left streaming.
    let abort_flag = *abort_rx.borrow();
    if let Some(msgs) = session["messages"].as_array_mut() {
        for m in msgs.iter_mut() {
            if m["role"] == "assistant" && m["status"] == "streaming" {
                if abort_flag {
                    m["status"] = json!("stopped");
                    m["stopped"] = json!(true);
                } else {
                    m["status"] = json!("error");
                    if m.get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .is_empty()
                    {
                        m["error"] = json!("Ответ не был завершён.");
                    }
                }
            }
        }
    }
}

#[allow(dead_code)]
fn _keep_imports() {
    let _: Option<LlmToolDef> = None;
    let _ = truncate_chars("", 0);
    let _ = estimate_tokens("");
    let _ = ToolCallOut {
        id: String::new(),
        name: String::new(),
        arguments: String::new(),
    };
}
