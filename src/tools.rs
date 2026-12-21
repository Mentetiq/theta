#[cfg(windows)]
use crate::store;
use crate::util::{now_ms, truncate_chars};
use regex::Regex;
use serde_json::{json, Value};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::sync::watch;

pub const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "dist",
    "build",
    "out",
    "coverage",
    ".next",
    ".nuxt",
    ".output",
    ".vercel",
    ".cache",
    ".turbo",
    ".parcel-cache",
    ".svelte-kit",
    ".astro",
    ".venv",
    "venv",
    "env",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".tox",
    "target",
    "vendor",
    ".idea",
    ".gradle",
    ".dart_tool",
];

const MAX_FILE_BYTES: u64 = 2_000_000;
const MAX_WRITE_BYTES: usize = 1_500_000;
const MAX_READ_CHARS: usize = 42_000;

#[derive(Clone, Debug)]
pub struct ChangeDraft {
    pub path: String,
    pub kind: String,
    pub before: Option<String>,
    pub after: String,
    pub tool: String,
}

#[derive(Clone, Debug, Default)]
pub struct ToolExecution {
    pub result: String,
    pub is_error: bool,
    pub change: Option<ChangeDraft>,
}

impl ToolExecution {
    pub fn ok(result: impl Into<String>) -> Self {
        Self {
            result: result.into(),
            is_error: false,
            change: None,
        }
    }
    pub fn err(result: impl Into<String>) -> Self {
        Self {
            result: result.into(),
            is_error: true,
            change: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Path safety

fn normalize_rel(input: &str) -> Result<String, String> {
    let raw = input.trim().replace('\\', "/");
    if raw.is_empty() || raw == "." {
        return Ok(String::new());
    }
    let raw = raw.trim_start_matches('/');
    let p = Path::new(raw);
    let mut parts: Vec<String> = Vec::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => parts.push(seg.to_string_lossy().to_string()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("Путь выходит за пределы папки проекта.".into());
            }
        }
    }
    Ok(parts.join("/"))
}

pub fn resolve_inside_workspace(
    workspace: &str,
    input_path: &str,
) -> Result<(PathBuf, String), String> {
    let root =
        fs::canonicalize(workspace).map_err(|_| "Рабочая папка проекта недоступна.".to_string())?;
    if !root.is_dir() {
        return Err("Рабочая папка проекта недоступна.".into());
    }
    let rel = normalize_rel(input_path)?;
    if rel.is_empty() {
        return Err("Не указан путь к файлу.".into());
    }
    let candidate = root.join(&rel);
    // Check the nearest existing ancestor stays inside the workspace (symlink safety).
    let mut probe = candidate.clone();
    loop {
        if probe.exists() {
            let canon = fs::canonicalize(&probe).map_err(|e| e.to_string())?;
            if !canon.starts_with(&root) {
                return Err("Путь выходит за пределы папки проекта.".into());
            }
            break;
        }
        match probe.parent() {
            Some(p) if p.starts_with(&root) => probe = p.to_path_buf(),
            _ => return Err("Путь выходит за пределы папки проекта.".into()),
        }
    }
    // Use the canonical path of the candidate when it exists to avoid symlink escapes.
    let final_path = if candidate.exists() {
        fs::canonicalize(&candidate).map_err(|e| e.to_string())?
    } else {
        candidate
    };
    if !final_path.starts_with(&root) {
        return Err("Путь выходит за пределы папки проекта.".into());
    }
    Ok((final_path, rel))
}

pub fn assert_workspace_usable(workspace: &str) -> Result<(), String> {
    let root = fs::canonicalize(workspace)
        .map_err(|_| "Рабочая папка проекта больше не существует.".to_string())?;
    if !root.is_dir() {
        return Err("Рабочая папка проекта недоступна.".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Directory listing & search

fn walk_files(
    current: &Path,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<PathBuf>,
    limit: usize,
) {
    if depth > max_depth || out.len() >= limit {
        return;
    }
    let Ok(rd) = fs::read_dir(current) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for e in entries {
        if out.len() >= limit {
            return;
        }
        let path = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if IGNORED_DIRS.contains(&name.as_str()) {
                continue;
            }
            out.push(path.clone());
            walk_files(&path, depth + 1, max_depth, out, limit);
        } else if ft.is_file() {
            out.push(path);
        }
    }
}

fn rel_forward(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

pub fn list_tree(workspace: &str, rel_path: &str) -> Result<Vec<Value>, String> {
    let root = fs::canonicalize(workspace).map_err(|_| "Рабочая папка недоступна.".to_string())?;
    let rel = normalize_rel(rel_path)?;
    let dir = if rel.is_empty() {
        root.clone()
    } else {
        fs::canonicalize(root.join(&rel)).map_err(|e| e.to_string())?
    };
    if !dir.starts_with(&root) {
        return Err("Путь выходит за пределы папки проекта.".into());
    }
    if !dir.is_dir() {
        return Err("Это не папка.".into());
    }
    let mut items: Vec<(bool, String, Value)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if IGNORED_DIRS.contains(&name.as_str()) {
                    continue;
                }
                let p = e.path();
                items.push((
                    true,
                    name.to_lowercase(),
                    json!({
                        "name": name,
                        "path": rel_forward(&root, &p),
                        "type": "dir",
                    }),
                ));
            } else if ft.is_file() {
                let p = e.path();
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                items.push((
                    false,
                    name.to_lowercase(),
                    json!({
                        "name": name,
                        "path": rel_forward(&root, &p),
                        "type": "file",
                        "size": size,
                    }),
                ));
            }
        }
    }
    items.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    Ok(items.into_iter().map(|(_, _, v)| v).collect())
}

pub fn find_workspace_files(workspace: &str, query: &str) -> Result<Vec<String>, String> {
    let root = fs::canonicalize(workspace).map_err(|_| "Рабочая папка недоступна.".to_string())?;
    let mut files = Vec::new();
    walk_files(&root, 0, 8, &mut files, 6000);
    let q = query.trim().to_lowercase();
    let mut rels: Vec<String> = Vec::new();
    for f in files {
        let rel = rel_forward(&root, &f);
        if q.is_empty() || rel.to_lowercase().contains(&q) {
            rels.push(rel);
        }
        if rels.len() >= 40 {
            break;
        }
    }
    Ok(rels)
}

pub fn read_workspace_file(workspace: &str, rel_path: &str) -> Result<Value, String> {
    let (abs, rel) = resolve_inside_workspace(workspace, rel_path)?;
    let meta = fs::metadata(&abs).map_err(|e| format!("Файл не найден: {e}"))?;
    if meta.is_dir() {
        return Err("Это папка, а не файл.".into());
    }
    if meta.len() > 8_000_000 {
        return Err("Файл слишком большой для редактора (максимум 8 МБ).".into());
    }
    let buf = fs::read(&abs).map_err(|e| e.to_string())?;
    let binary = buf.iter().take(8000).any(|b| *b == 0);
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let content = String::from_utf8_lossy(&buf).to_string();
    Ok(json!({
        "path": rel,
        "content": content,
        "size": meta.len(),
        "mtimeMs": mtime_ms,
        "truncated": false,
        "binary": binary,
    }))
}

pub fn write_workspace_file(
    workspace: &str,
    rel_path: &str,
    content: &str,
) -> Result<Value, String> {
    let (abs, rel) = resolve_inside_workspace(workspace, rel_path)?;
    if content.len() > 8_000_000 {
        return Err("Слишком большой объём текста для записи.".into());
    }
    if let Some(parent) = abs.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&abs, content.as_bytes()).map_err(|e| e.to_string())?;
    let meta = fs::metadata(&abs).map_err(|e| e.to_string())?;
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or_else(now_ms);
    Ok(json!({ "path": rel, "size": meta.len(), "mtimeMs": mtime_ms }))
}

// ---------------------------------------------------------------------------
// Tool implementations

fn binary_probe(buf: &[u8]) -> bool {
    buf.iter().take(8000).any(|b| *b == 0)
}

fn workspace_of(ctx_workspace: &str) -> Result<PathBuf, String> {
    fs::canonicalize(ctx_workspace)
        .map_err(|_| "Рабочая папка проекта больше не существует.".to_string())
}

fn tool_read_file(workspace: &str, args: &Value) -> ToolExecution {
    let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
    if path.trim().is_empty() {
        return ToolExecution::err("Не указан path.");
    }
    let (abs, rel) = match resolve_inside_workspace(workspace, path) {
        Ok(v) => v,
        Err(e) => return ToolExecution::err(e),
    };
    let meta = match fs::metadata(&abs) {
        Ok(m) => m,
        Err(_) => return ToolExecution::err(format!("Файл не найден: {rel}")),
    };
    if meta.is_dir() {
        return ToolExecution::err(format!("{rel} — это папка. Используй list_files."));
    }
    if meta.len() > MAX_FILE_BYTES {
        return ToolExecution::err(format!(
            "Файл больше {} КБ. Прочитай часть через grep или уменьши файл.",
            MAX_FILE_BYTES / 1000
        ));
    }
    let buf = match fs::read(&abs) {
        Ok(b) => b,
        Err(e) => return ToolExecution::err(e.to_string()),
    };
    if binary_probe(&buf) {
        return ToolExecution::err(format!("{rel} — бинарный файл, не текст."));
    }
    let text = String::from_utf8_lossy(&buf);
    let offset = args
        .get("offset")
        .and_then(|v| v.as_i64())
        .unwrap_or(1)
        .max(1) as usize;
    let limit = args
        .get("limit")
        .and_then(|v| v.as_i64())
        .unwrap_or(250)
        .clamp(1, 600) as usize;
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let total = lines.len();
    let start = (offset - 1).min(total);
    let end = (start + limit).min(total);
    let mut out = String::new();
    for (i, line) in lines[start..end].iter().enumerate() {
        out.push_str(&format!("{}: {}\n", start + i + 1, line));
    }
    if out.chars().count() > MAX_READ_CHARS {
        let truncated: String = out.chars().take(MAX_READ_CHARS).collect();
        out = format!("{truncated}\n… [вывод сокращён: файл слишком длинный]");
    }
    if total > end {
        out.push_str(&format!(
            "\n… [показаны строки {start_1}–{end} из {total}; используй offset для продолжения]",
            start_1 = start + 1
        ));
    }
    ToolExecution::ok(format!(
        "Файл {rel} (строки {}-{} из {}):\n{}",
        start + 1,
        end.max(start),
        total,
        out.trim_end()
    ))
}

fn glob_to_regex(glob: &str) -> Option<Regex> {
    let mut pat = String::from("^");
    let chars: Vec<char> = glob.replace('\\', "/").chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '*' {
            if chars.get(i + 1) == Some(&'*') {
                pat.push_str(".*");
                i += 2;
                if chars.get(i) == Some(&'/') {
                    pat.push_str("/?");
                    i += 1;
                }
                continue;
            } else {
                pat.push_str("[^/]*");
            }
        } else if c == '?' {
            pat.push_str("[^/]");
        } else {
            pat.push_str(&regex::escape(&c.to_string()));
        }
        i += 1;
    }
    pat.push('$');
    Regex::new(&pat).ok()
}

fn tool_list_files(workspace: &str, args: &Value) -> ToolExecution {
    let root = match workspace_of(workspace) {
        Ok(r) => r,
        Err(e) => return ToolExecution::err(e),
    };
    let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let base =
        match resolve_inside_workspace(workspace, if rel.trim().is_empty() { "." } else { rel }) {
            Ok((p, _)) => p,
            Err(_) => {
                if rel.trim().is_empty() || rel.trim() == "." {
                    root.clone()
                } else {
                    return ToolExecution::err("Указанная папка не найдена.");
                }
            }
        };
    let base = if base.is_dir() {
        base
    } else {
        return ToolExecution::err("Указанный путь не является папкой.");
    };
    let depth = args
        .get("depth")
        .and_then(|v| v.as_i64())
        .unwrap_or(3)
        .clamp(1, 5) as usize;
    let pattern = args
        .get("pattern")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let glob_re = if pattern.is_empty() {
        None
    } else {
        glob_to_regex(&pattern)
    };
    let mut files: Vec<PathBuf> = Vec::new();
    walk_files(&base, 1, depth, &mut files, 800);
    let mut lines: Vec<String> = Vec::new();
    for p in files {
        let r = rel_forward(&root, &p);
        if let Some(re) = &glob_re {
            let rel_to_base = p
                .strip_prefix(&base)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            if !re.is_match(&rel_to_base) && !re.is_match(&r) {
                continue;
            }
        }
        if p.is_dir() {
            lines.push(format!("{r}/"));
        } else {
            lines.push(r);
        }
        if lines.len() >= 400 {
            lines.push("… [список сокращён, используй path или pattern]".into());
            break;
        }
    }
    if lines.is_empty() {
        return ToolExecution::ok("Файлов не найдено.");
    }
    ToolExecution::ok(format!(
        "Содержимое {}:\n{}",
        if rel.trim().is_empty() { "." } else { rel },
        lines.join("\n")
    ))
}

fn tool_grep(workspace: &str, args: &Value, abort: &watch::Receiver<bool>) -> ToolExecution {
    let root = match workspace_of(workspace) {
        Ok(r) => r,
        Err(e) => return ToolExecution::err(e),
    };
    let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
    if pattern.is_empty() {
        return ToolExecution::err("Не указан pattern.");
    }
    let case_sensitive = args
        .get("case_sensitive")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let re_src = format!("{}{}", if case_sensitive { "" } else { "(?i)" }, pattern);
    let re = match Regex::new(&re_src) {
        Ok(r) => r,
        Err(e) => return ToolExecution::err(format!("Неверное регулярное выражение: {e}")),
    };
    let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let search_root = if rel.trim().is_empty() || rel.trim() == "." {
        root.clone()
    } else {
        match resolve_inside_workspace(workspace, rel) {
            Ok((p, _)) => p,
            Err(e) => return ToolExecution::err(e),
        }
    };
    let glob = args
        .get("glob")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let glob_re = if glob.is_empty() {
        None
    } else {
        glob_to_regex(&glob)
    };
    let mut files: Vec<PathBuf> = Vec::new();
    if search_root.is_file() {
        files.push(search_root.clone());
    } else {
        walk_files(&search_root, 0, 12, &mut files, 8000);
    }
    let mut matches: Vec<String> = Vec::new();
    'outer: for f in files {
        if *abort.borrow() {
            break;
        }
        if f.is_dir() {
            continue;
        }
        let r = rel_forward(&root, &f);
        if let Some(gr) = &glob_re {
            let fname = f
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            if !gr.is_match(&r)
                && !gr.is_match(&fname)
                && !gr.is_match(&rel_forward(&search_root, &f))
            {
                continue;
            }
        }
        let Ok(meta) = fs::metadata(&f) else { continue };
        if meta.len() > MAX_FILE_BYTES {
            continue;
        }
        let Ok(buf) = fs::read(&f) else { continue };
        if binary_probe(&buf) {
            continue;
        }
        let text = String::from_utf8_lossy(&buf);
        for (idx, line) in text.lines().enumerate() {
            if re.is_match(line) {
                let line_trim = if line.chars().count() > 400 {
                    format!("{}…", line.chars().take(400).collect::<String>())
                } else {
                    line.to_string()
                };
                matches.push(format!("{}:{}: {}", r, idx + 1, line_trim));
                if matches.len() >= 200 {
                    matches.push("… [слишком много совпадений, уточни запрос]".into());
                    break 'outer;
                }
            }
        }
    }
    if matches.is_empty() {
        return ToolExecution::ok(format!("Совпадений для «{pattern}» не найдено."));
    }
    ToolExecution::ok(matches.join("\n"))
}

fn assert_write_size(content: &str) -> Result<(), String> {
    if content.len() > MAX_WRITE_BYTES {
        return Err(format!(
            "Файл больше {} КБ — слишком большой для записи.",
            MAX_WRITE_BYTES / 1000
        ));
    }
    Ok(())
}

fn tool_write_file(workspace: &str, args: &Value) -> ToolExecution {
    let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
    if path.trim().is_empty() {
        return ToolExecution::err("Не указан path.");
    }
    if let Err(e) = assert_write_size(content) {
        return ToolExecution::err(e);
    }
    let (abs, rel) = match resolve_inside_workspace(workspace, path) {
        Ok(v) => v,
        Err(e) => return ToolExecution::err(e),
    };
    if abs.is_dir() {
        return ToolExecution::err(format!("{rel} — это папка."));
    }
    let existed = abs.exists();
    let before = if existed {
        fs::read_to_string(&abs).ok()
    } else {
        None
    };
    if existed && before.is_none() {
        return ToolExecution::err(format!(
            "{rel} существует и не является текстовым UTF-8 файлом."
        ));
    }
    if let Some(parent) = abs.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            return ToolExecution::err(e.to_string());
        }
    }
    if let Err(e) = fs::write(&abs, content.as_bytes()) {
        return ToolExecution::err(e.to_string());
    }
    let verb = if existed {
        "Файл перезаписан"
    } else {
        "Файл создан"
    };
    ToolExecution {
        result: format!("{verb}: {rel} ({} байт).", content.len()),
        is_error: false,
        change: Some(ChangeDraft {
            path: rel,
            kind: if existed {
                "write".into()
            } else {
                "create".into()
            },
            before,
            after: content.to_string(),
            tool: "write_file".into(),
        }),
    }
}

fn tool_edit_file(workspace: &str, args: &Value) -> ToolExecution {
    let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let old_string = args
        .get("old_string")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let new_string = args
        .get("new_string")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let replace_all = args
        .get("replace_all")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if path.trim().is_empty() {
        return ToolExecution::err("Не указан path.");
    }
    if old_string.is_empty() {
        return ToolExecution::err("old_string не может быть пустым.");
    }
    let (abs, rel) = match resolve_inside_workspace(workspace, path) {
        Ok(v) => v,
        Err(e) => return ToolExecution::err(e),
    };
    if !abs.exists() {
        return ToolExecution::err(format!("Файл не найден: {rel}"));
    }
    if abs.is_dir() {
        return ToolExecution::err(format!("{rel} — это папка."));
    }
    let before = match fs::read_to_string(&abs) {
        Ok(t) => t,
        Err(e) => return ToolExecution::err(format!("Не удалось прочитать {rel}: {e}")),
    };
    let count = before.matches(old_string).count();
    if count == 0 {
        return ToolExecution::err(format!(
            "old_string не найден в {rel}. Прочитай файл заново и укажи точный текст."
        ));
    }
    if count > 1 && !replace_all {
        return ToolExecution::err(format!("old_string встречается {count} раз в {rel}. Добавь больше контекста или установи replace_all=true."));
    }
    let after = if replace_all {
        before.replace(old_string, new_string)
    } else {
        before.replacen(old_string, new_string, 1)
    };
    if let Err(e) = assert_write_size(&after) {
        return ToolExecution::err(e);
    }
    if let Err(e) = fs::write(&abs, after.as_bytes()) {
        return ToolExecution::err(e.to_string());
    }
    let replaced = if replace_all { count } else { 1 };
    ToolExecution {
        result: format!("Файл отредактирован: {rel} (заменено вхождений: {replaced})."),
        is_error: false,
        change: Some(ChangeDraft {
            path: rel,
            kind: "edit".into(),
            before: Some(before),
            after,
            tool: "edit_file".into(),
        }),
    }
}

pub fn strip_html(html: &str) -> (String, String) {
    let title_re = Regex::new(r"(?is)<title[^>]*>(.*?)</title>").ok();
    let title = title_re
        .and_then(|re| re.captures(html))
        .map(|c| c[1].trim().to_string())
        .unwrap_or_default();
    let mut text = html.to_string();
    for pat in [
        r"(?is)<script[^>]*>.*?</script>",
        r"(?is)<style[^>]*>.*?</style>",
        r"(?is)<noscript[^>]*>.*?</noscript>",
        r"(?s)<!--.*?-->",
    ] {
        if let Ok(re) = Regex::new(pat) {
            text = re.replace_all(&text, " ").to_string();
        }
    }
    for (pat, repl) in [
        (
            r"(?i)</(p|div|section|article|header|footer|li|tr|h[1-6]|pre|blockquote)>",
            "\n",
        ),
        (r"(?i)<br\s*/?>", "\n"),
        (r"(?i)</t[dh]>", " | "),
    ] {
        if let Ok(re) = Regex::new(pat) {
            text = re.replace_all(&text, repl).to_string();
        }
    }
    if let Ok(re) = Regex::new(r"(?s)<[^>]+>") {
        text = re.replace_all(&text, " ").to_string();
    }
    let text = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    let cleaned = text
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (title, cleaned)
}

pub fn ip_is_blocked(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || o == [100, 100, 100, 200]
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_is_blocked(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            (seg[0] & 0xffc0) == 0xfe80
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6 == std::net::Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)
        }
    }
}

pub fn blocked_fetch_hostname(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(
        h.as_str(),
        "metadata.google.internal" | "metadata.goog" | "metadata" | "instance-data"
    ) || h.ends_with(".metadata.google.internal")
}

/// Block cloud metadata / link-local targets while still allowing normal
/// localhost and LAN preview URLs that Theta uses for development.
async fn validate_fetch_url(url: &reqwest::Url) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("URL должен начинаться с http:// или https://.".into());
    }
    let raw_host = url
        .host_str()
        .ok_or_else(|| "В URL не указан адрес.".to_string())?;
    let host = raw_host.trim_start_matches('[').trim_end_matches(']');
    if blocked_fetch_hostname(host) {
        return Err("Доступ к служебным metadata-адресам запрещён.".into());
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        if ip_is_blocked(ip) {
            return Err("Доступ к link-local/metadata-адресам запрещён.".into());
        }
        return Ok(());
    }
    let port = url.port_or_known_default().unwrap_or(80);
    if let Ok(addrs) = tokio::net::lookup_host((host, port)).await {
        for addr in addrs {
            if ip_is_blocked(addr.ip()) {
                return Err(
                    "Адрес перенаправляет на link-local/metadata-сеть — запрос заблокирован."
                        .into(),
                );
            }
        }
    }
    Ok(())
}

async fn tool_fetch_url(args: &Value, abort_rx: &watch::Receiver<bool>) -> ToolExecution {
    let url = args
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return ToolExecution::err("URL должен начинаться с http:// или https://.");
    }
    let method = args
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("GET")
        .to_uppercase();
    let body = args
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Theta/3.5")
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default();
    let parsed = match reqwest::Url::parse(&url) {
        Ok(u) => u,
        Err(_) => return ToolExecution::err("Некорректный URL."),
    };
    if let Err(e) = validate_fetch_url(&parsed).await {
        return ToolExecution::err(e);
    }
    let mut current_url = parsed;
    let mut current_method = method;
    let mut current_body = body;
    let mut redirects = 0usize;
    let mut abort_watch = abort_rx.clone();
    let res = loop {
        if *abort_rx.borrow() {
            return ToolExecution::err("Запрос отменён.");
        }
        let req = if current_method == "POST" {
            let mut r = client.post(current_url.clone());
            if !current_body.is_empty() {
                if serde_json::from_str::<Value>(&current_body).is_ok() {
                    r = r
                        .header("Content-Type", "application/json")
                        .body(current_body.clone());
                } else {
                    r = r
                        .header("Content-Type", "text/plain; charset=utf-8")
                        .body(current_body.clone());
                }
            }
            r
        } else {
            client.get(current_url.clone())
        };
        let sent = tokio::select! {
            _ = abort_watch.changed() => return ToolExecution::err("Запрос отменён."),
            r = req.send() => r,
        };
        let res = match sent {
            Ok(r) => r,
            Err(e) => {
                let msg = crate::util::redact_secrets(
                    &format!("Не удалось загрузить {}: {e}", current_url),
                    &[],
                );
                return ToolExecution::err(msg);
            }
        };
        let status = res.status();
        if status.is_redirection() {
            if let Some(loc) = res.headers().get("location").and_then(|v| v.to_str().ok()) {
                redirects += 1;
                if redirects > 8 {
                    return ToolExecution::err("Слишком много перенаправлений.");
                }
                let next = match current_url.join(loc) {
                    Ok(u) => u,
                    Err(_) => return ToolExecution::err("Некорректный адрес перенаправления."),
                };
                if let Err(e) = validate_fetch_url(&next).await {
                    return ToolExecution::err(format!("Перенаправление заблокировано: {e}"));
                }
                let code = status.as_u16();
                if code == 303 || ((code == 301 || code == 302) && current_method == "POST") {
                    current_method = "GET".to_string();
                    current_body.clear();
                }
                current_url = next;
                continue;
            }
        }
        break res;
    };
    let status = res.status();
    let final_url = res.url().to_string();
    let content_type = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let max_bytes = 600_000usize;
    let mut bytes: Vec<u8> = Vec::new();
    let mut truncated = false;
    let mut res = res;
    loop {
        match res.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len() >= max_bytes {
                    truncated = true;
                    break;
                }
                let remain = max_bytes - bytes.len();
                if chunk.len() > remain {
                    bytes.extend_from_slice(&chunk[..remain]);
                    truncated = true;
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(e) => return ToolExecution::err(format!("Не удалось прочитать ответ: {e}")),
        }
    }
    let slice = &bytes[..];
    let raw = String::from_utf8_lossy(slice).to_string();
    let mut rendered;
    if content_type.contains("html")
        || raw
            .trim_start()
            .to_lowercase()
            .starts_with("<!doctype html")
        || raw.trim_start().to_lowercase().starts_with("<html")
    {
        let (title, text) = strip_html(&raw);
        rendered = String::new();
        if !title.is_empty() {
            rendered.push_str(&format!("# {title}\n\n"));
        }
        rendered.push_str(&text);
    } else if content_type.contains("json") {
        rendered = match serde_json::from_str::<Value>(&raw) {
            Ok(v) => serde_json::to_string_pretty(&v).unwrap_or(raw.clone()),
            Err(_) => raw.clone(),
        };
    } else {
        rendered = raw.clone();
    }
    if truncated {
        rendered.push_str("\n… [ответ был обрезан при загрузке]");
    }
    let max_out = 32_000usize;
    if rendered.chars().count() > max_out {
        rendered = format!(
            "{}\n… [содержимое сокращено: {} символов]",
            rendered.chars().take(max_out).collect::<String>(),
            rendered.chars().count()
        );
    }
    let prefix = format!(
        "URL: {final_url}\nСтатус: {}\nТип: {}\n",
        status.as_u16(),
        if content_type.is_empty() {
            "неизвестно"
        } else {
            &content_type
        }
    );
    if !status.is_success() {
        return ToolExecution::ok(format!("{prefix}\n{rendered}"));
    }
    ToolExecution::ok(format!("{prefix}\n{rendered}"))
}

pub fn tool_load_skill(args: &Value, skills: &[Value]) -> ToolExecution {
    let enabled: Vec<&Value> = skills
        .iter()
        .filter(|s| s.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true))
        .collect();
    if enabled.is_empty() {
        return ToolExecution::err("Сейчас нет включённых навыков.");
    }
    let wanted = args
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let norm = |s: &str| s.to_lowercase().replace('ё', "е");
    let found = enabled.iter().find(|s| {
        norm(s.get("name").and_then(|v| v.as_str()).unwrap_or("")) == norm(&wanted)
            || s.get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_lowercase()
                == wanted
    });
    let Some(skill) = found else {
        let names: Vec<String> = enabled
            .iter()
            .map(|s| {
                s.get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        return ToolExecution::err(format!(
            "Навык «{}» не найден. Доступные навыки: {}.",
            args.get("name").and_then(|v| v.as_str()).unwrap_or(""),
            names.join(", ")
        ));
    };
    if let Some(file) = args
        .get("file")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        return match crate::skills::read_skill_file(skill, file) {
            Ok(text) => ToolExecution::ok(format!(
                "Файл навыка {} / {file}:\n\n{text}",
                skill.get("name").and_then(|v| v.as_str()).unwrap_or("")
            )),
            Err(e) => ToolExecution::err(e),
        };
    }
    let name = skill.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let desc = skill
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let instr = skill
        .get("instructions")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let dir = skill.get("dir").and_then(|v| v.as_str()).unwrap_or("");
    let files: Vec<String> = skill
        .get("files")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|f| f.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let mut out = format!(
        "# Навык: {name}\n{}\n{instr}",
        if desc.is_empty() {
            String::new()
        } else {
            format!("\n{desc}\n")
        }
    );
    out.push_str(&format!("\n\nПапка навыка: {dir}"));
    if !files.is_empty() {
        let shown: Vec<&str> = files.iter().take(40).map(|s| s.as_str()).collect();
        out.push_str(&format!(
            "\nДополнительные файлы навыка: {}",
            shown.join(", ")
        ));
        out.push_str("\nЧтобы прочитать нужный файл навыка, вызови load_skill с тем же name и параметром file (например, references/… или scripts/…).");
    }
    ToolExecution::ok(out)
}

// ---------------------------------------------------------------------------
// Shell execution

#[cfg(windows)]
pub fn shell_helper_path() -> PathBuf {
    PathBuf::from(store::data_dir()).join("shell-helper.ps1")
}

#[cfg(windows)]
pub fn ensure_shell_helper() -> Result<PathBuf, String> {
    let file = shell_helper_path();
    if let Some(parent) = file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let script = r#"$ErrorActionPreference = 'Continue'
try {
  [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
  $OutputEncoding = [Console]::OutputEncoding
} catch {}
try {
  $PSDefaultParameterValues['Get-Content:Encoding'] = 'UTF8'
  $PSDefaultParameterValues['Set-Content:Encoding'] = 'UTF8'
  $PSDefaultParameterValues['Add-Content:Encoding'] = 'UTF8'
  $PSDefaultParameterValues['Out-File:Encoding'] = 'UTF8'
} catch {}
$cmd = $env:THETA_SHELL_COMMAND
if ([string]::IsNullOrWhiteSpace($cmd)) { exit 0 }
$global:LASTEXITCODE = 0
try {
  # When a bridge passes a prompt on stdin, forward those lines to the command
  # so PowerShell commands can read them via $input and native commands via stdin.
  $inp = @($input)
  if ($inp.Count -gt 0) {
    $inp | & ([ScriptBlock]::Create($cmd))
  } else {
    & ([ScriptBlock]::Create($cmd))
  }
} catch {
  [Console]::Error.WriteLine($_.ToString())
  exit 1
}
if ($null -ne $LASTEXITCODE) { exit $LASTEXITCODE }
exit 0
"#;
    fs::write(&file, script).map_err(|e| e.to_string())?;
    Ok(file)
}

pub async fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        let _ = tokio::process::Command::new("taskkill")
            .args(["/pid", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    #[cfg(not(windows))]
    {
        let _ = tokio::process::Command::new("pkill")
            .args(["-TERM", "-P", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
}

pub struct ShellCapture {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: i64,
    pub timed_out: bool,
    pub aborted: bool,
}

async fn read_capped<R: tokio::io::AsyncRead + Unpin>(reader: Option<R>, cap: usize) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    let Some(mut reader) = reader else {
        return Vec::new();
    };
    let mut out: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if out.len() < cap {
                    let take = (cap - out.len()).min(n);
                    out.extend_from_slice(&buf[..take]);
                }
                // Keep draining after the cap so the child never blocks on a full pipe.
            }
        }
    }
    out
}

pub async fn run_shell_capture(
    command: &str,
    cwd: &str,
    timeout_secs: u64,
    abort_rx: watch::Receiver<bool>,
) -> Result<ShellCapture, String> {
    run_shell_capture_input(command, cwd, timeout_secs, abort_rx, None).await
}

pub async fn run_shell_capture_input(
    command: &str,
    cwd: &str,
    timeout_secs: u64,
    mut abort_rx: watch::Receiver<bool>,
    input: Option<String>,
) -> Result<ShellCapture, String> {
    let started = now_ms();
    let has_input = input.is_some();
    #[cfg(windows)]
    let mut cmd = {
        let helper = ensure_shell_helper()?;
        let mut c = tokio::process::Command::new("powershell.exe");
        c.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&helper)
        .env("THETA_SHELL_COMMAND", command)
        .creation_flags(0x08000000); // CREATE_NO_WINDOW
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let shell = crate::util::unix_shell();
        let mut c = tokio::process::Command::new(shell);
        if shell.ends_with("bash") {
            c.args(["-lc", command]);
        } else {
            c.args(["-c", command]);
        }
        c
    };
    cmd.current_dir(cwd)
        .stdin(if has_input {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| {
        if cfg!(windows) {
            format!("Не удалось запустить PowerShell: {e}")
        } else {
            format!("Не удалось запустить оболочку: {e}")
        }
    })?;
    let pid = child.id().unwrap_or(0);
    let mut stdin_pipe = child.stdin.take();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    if let (Some(mut pipe), Some(data)) = (stdin_pipe.take(), input) {
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let _ = pipe.write_all(data.as_bytes()).await;
            let _ = pipe.shutdown().await;
        });
    }
    let out_task = tokio::spawn(async move { read_capped(stdout_pipe, 512_000).await });
    let err_task = tokio::spawn(async move { read_capped(stderr_pipe, 512_000).await });
    let mut timed_out = false;
    let mut aborted = false;
    let status;
    tokio::select! {
        s = child.wait() => {
            status = s.ok();
        }
        _ = tokio::time::sleep(Duration::from_secs(timeout_secs)) => {
            timed_out = true;
            if pid != 0 { kill_process_tree(pid).await; }
            let _ = child.kill().await;
            status = child.wait().await.ok();
        }
        _ = abort_rx.changed() => {
            aborted = true;
            if pid != 0 { kill_process_tree(pid).await; }
            let _ = child.kill().await;
            status = child.wait().await.ok();
        }
    }
    let out_bytes = out_task.await.unwrap_or_default();
    let err_bytes = err_task.await.unwrap_or_default();
    let mut stdout = String::from_utf8_lossy(&out_bytes).to_string();
    let mut stderr = String::from_utf8_lossy(&err_bytes).to_string();
    let cap = 30_000usize;
    if stdout.len() > cap {
        stdout = format!("{}\n… [вывод сокращён]", truncate_chars(&stdout, cap));
    }
    if stderr.len() > cap {
        stderr = format!("{}\n… [вывод сокращён]", truncate_chars(&stderr, cap));
    }
    Ok(ShellCapture {
        exit_code: status.and_then(|s| s.code()),
        stdout,
        stderr,
        duration_ms: now_ms() - started,
        timed_out,
        aborted,
    })
}

async fn tool_run_command(
    workspace: &str,
    args: &Value,
    abort_rx: &watch::Receiver<bool>,
) -> ToolExecution {
    let command = args
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if command.is_empty() {
        return ToolExecution::err("Не указана команда.");
    }
    let timeout = args
        .get("timeout")
        .and_then(|v| v.as_i64())
        .unwrap_or(60)
        .clamp(1, 300) as u64;
    let cwd_rel = args.get("cwd").and_then(|v| v.as_str()).unwrap_or("");
    let cwd = if cwd_rel.trim().is_empty() || cwd_rel.trim() == "." {
        match workspace_of(workspace) {
            Ok(r) => r,
            Err(e) => return ToolExecution::err(e),
        }
    } else {
        match resolve_inside_workspace(workspace, cwd_rel) {
            Ok((p, _)) => p,
            Err(e) => return ToolExecution::err(e),
        }
    };
    let cap = match run_shell_capture(&command, &cwd.to_string_lossy(), timeout, abort_rx.clone())
        .await
    {
        Ok(c) => c,
        Err(e) => return ToolExecution::err(e),
    };
    if cap.aborted {
        return ToolExecution::err("Выполнение остановлено пользователем.");
    }
    if cap.timed_out {
        return ToolExecution::err(format!("Команда превысила лимит времени ({timeout} с) и была остановлена.\n--- stdout ---\n{}\n--- stderr ---\n{}", cap.stdout.trim_end(), cap.stderr.trim_end()));
    }
    let code = cap.exit_code.unwrap_or(-1);
    let result = format!(
        "exit_code: {code}\nduration_ms: {}\n--- stdout ---\n{}\n--- stderr ---\n{}",
        cap.duration_ms,
        cap.stdout.trim_end(),
        cap.stderr.trim_end()
    );
    ToolExecution::ok(result)
}

// ---------------------------------------------------------------------------
// Dispatcher

pub async fn execute_tool(
    name: &str,
    args: &Value,
    workspace: &str,
    skills: &[Value],
    abort_rx: &watch::Receiver<bool>,
) -> ToolExecution {
    if *abort_rx.borrow() {
        return ToolExecution::err("Операция отменена.");
    }
    if let Err(e) = assert_workspace_usable(workspace) {
        return ToolExecution::err(e);
    }
    if crate::browser::is_browser_tool(name) {
        if let Some((result, is_error)) = crate::browser::run_agent_tool(name, args).await {
            return ToolExecution {
                result,
                is_error,
                change: None,
            };
        }
    }
    match name {
        "read_file" => tool_read_file(workspace, args),
        "list_files" => tool_list_files(workspace, args),
        "grep" => tool_grep(workspace, args, abort_rx),
        "write_file" => tool_write_file(workspace, args),
        "edit_file" => tool_edit_file(workspace, args),
        "run_command" => tool_run_command(workspace, args, abort_rx).await,
        "fetch_url" => tool_fetch_url(args, abort_rx).await,
        "load_skill" => tool_load_skill(args, skills),
        _ => ToolExecution::err(format!("Неизвестный инструмент: {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_rel_accepts_relative_and_rejects_escapes() {
        assert_eq!(normalize_rel("").unwrap(), "");
        assert_eq!(normalize_rel(".").unwrap(), "");
        assert_eq!(normalize_rel("src/main.rs").unwrap(), "src/main.rs");
        assert_eq!(normalize_rel("./src//main.rs").unwrap(), "src/main.rs");
        assert!(normalize_rel("../secret.txt").is_err());
        assert!(normalize_rel("src/../../secret.txt").is_err());
        #[cfg(windows)]
        assert!(normalize_rel("C:/Windows/win.ini").is_err());
        #[cfg(not(windows))]
        assert_eq!(
            normalize_rel("C:/Windows/win.ini").unwrap(),
            "C:/Windows/win.ini"
        );
    }

    #[test]
    fn blocks_link_local_and_metadata_targets() {
        assert!(ip_is_blocked("169.254.169.254".parse().unwrap()));
        assert!(ip_is_blocked("fe80::1".parse().unwrap()));
        assert!(ip_is_blocked("::ffff:169.254.169.254".parse().unwrap()));
        assert!(ip_is_blocked("fd00:ec2::254".parse().unwrap()));
        assert!(!ip_is_blocked("127.0.0.1".parse().unwrap()));
        assert!(!ip_is_blocked("93.184.216.34".parse().unwrap()));
        assert!(blocked_fetch_hostname("metadata.google.internal"));
        assert!(blocked_fetch_hostname("metadata.google.internal."));
        assert!(!blocked_fetch_hostname("example.com"));
    }

    #[test]
    fn strip_html_removes_scripts_styles_and_tags() {
        let html = "<html><head><title>Demo</title><style>.x { color: red; }</style></head><body><p>Hello <b>world</b></p><script>alert('x')</script></body></html>";
        let (title, text) = strip_html(html);
        assert_eq!(title, "Demo");
        assert!(text.contains("Hello world"));
        assert!(!text.contains("alert"));
        assert!(!text.contains("color: red"));
        assert!(!text.contains('<'));
    }
}
