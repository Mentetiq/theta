use crate::store;
use crate::util::{collapse_ws, home_dir, now_ms, truncate_chars};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Discover and parse real Agent Skills (folders with a SKILL.md file and
/// optional references/, scripts/, assets/ resources).
///
/// The data directory is kept in its own OnceLock so discovery can run while
/// the main settings mutex is already held (never lock the store twice).
static SKILLS_DATA_DIR: OnceLock<String> = OnceLock::new();

pub fn init_data_dir(dir: &str) {
    let _ = SKILLS_DATA_DIR.set(dir.to_string());
}

pub fn theta_skills_dir() -> PathBuf {
    let base = match SKILLS_DATA_DIR.get() {
        Some(d) => d.clone(),
        None => store::data_dir(),
    };
    PathBuf::from(base).join("skills")
}

/// Deleted skills are moved here instead of disappearing. Any archived skill
/// can be installed back into Theta's skills folder with one click.
pub fn archive_dir() -> PathBuf {
    let base = match SKILLS_DATA_DIR.get() {
        Some(d) => d.clone(),
        None => store::data_dir(),
    };
    PathBuf::from(base).join("skills-archive")
}

/// Skills bundled with Theta. `rust-qua` is seeded into the Theta skills
/// folder on startup (unless the user archived it).
const BUNDLED_SKILLS: &[(&str, &str)] = &[(
    "rust-qua",
    include_str!("../assets/skills/rust-qua/SKILL.md"),
)];

pub fn seed_bundled_skills(hidden: &[String]) {
    let root = theta_skills_dir();
    let _ = fs::create_dir_all(&root);
    let hidden_lower: HashSet<String> = hidden.iter().map(|h| h.trim().to_lowercase()).collect();
    let mut existing_names: HashSet<String> = HashSet::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    collect_skill_dirs(&root, 2, &mut dirs, 200);
    for dir in dirs {
        if let Ok(text) = fs::read_to_string(dir.join("SKILL.md")) {
            let fallback = dir.file_name().and_then(|s| s.to_str()).unwrap_or("skill");
            let (name, _, _) = parse_skill_markdown(&text, fallback);
            existing_names.insert(name.trim().to_lowercase());
        }
    }
    for (key, content) in BUNDLED_SKILLS {
        if hidden_lower.contains(*key) || existing_names.contains(*key) {
            continue;
        }
        let dir = root.join(key);
        if fs::create_dir_all(&dir).is_ok() && !dir.join("SKILL.md").exists() {
            let _ = fs::write(dir.join("SKILL.md"), content);
        }
    }
}

fn push_root(roots: &mut Vec<(PathBuf, &'static str)>, path: PathBuf, source: &'static str) {
    if path.is_dir() && !roots.iter().any(|(p, _)| p == &path) {
        roots.push((path, source));
    }
}

fn skill_roots(workspace: &str, custom_dirs: &[String]) -> Vec<(PathBuf, &'static str)> {
    let mut roots: Vec<(PathBuf, &'static str)> = Vec::new();
    // Project skills take priority over user-level ones.
    if !workspace.trim().is_empty() {
        let ws = Path::new(workspace);
        for rel in [
            ".agents/skills",
            ".claude/skills",
            ".opencode/skills",
            ".opencode/skill",
        ] {
            push_root(&mut roots, ws.join(rel), "project");
        }
    }
    push_root(&mut roots, theta_skills_dir(), "theta");
    for d in custom_dirs {
        let p = PathBuf::from(d);
        if p.is_dir() && !roots.iter().any(|(x, _)| x == &p) {
            roots.push((p, "custom"));
        }
    }
    let home = PathBuf::from(home_dir());
    for rel in [
        ".agents/skills",
        ".claude/skills",
        ".codex/skills",
        ".config/opencode/skills",
        ".config/opencode/skill",
    ] {
        push_root(&mut roots, home.join(rel), "global");
    }
    roots
}

/// Parse YAML-ish frontmatter (name/description, quotes, folded/literal blocks)
/// and return (name, description, body).
pub fn parse_skill_markdown(text: &str, fallback_name: &str) -> (String, String, String) {
    let clean = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let raw = clean.trim_start_matches('\n').to_string();
    let mut name = String::new();
    let mut description = String::new();
    let mut body = raw.clone();
    if raw.starts_with("---\n") || raw == "---" {
        if let Some(rest) = raw.strip_prefix("---\n") {
            // Find the closing frontmatter line.
            let mut end_idx: Option<usize> = None;
            let mut offset = 0usize;
            for line in rest.split_inclusive('\n') {
                if line.trim_end_matches(['\r', '\n']).trim() == "---" {
                    end_idx = Some(offset);
                    break;
                }
                offset += line.len();
            }
            if let Some(end) = end_idx {
                let header = &rest[..end];
                let after = &rest[end..];
                let after = after.split_once('\n').map(|(_, b)| b).unwrap_or("");
                body = after.trim().to_string();
                // Parse simple YAML key/value pairs with support for multiline blocks.
                let lines: Vec<&str> = header.lines().collect();
                let mut i = 0;
                while i < lines.len() {
                    let line = lines[i];
                    let trimmed = line.trim();
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        i += 1;
                        continue;
                    }
                    if let Some(colon) = line.find(':') {
                        let key = line[..colon].trim().to_lowercase();
                        let val = line[colon + 1..].trim().to_string();
                        let mut full = val.clone();
                        let is_block = val.starts_with('|') || val.starts_with('>');
                        if is_block {
                            let folded = val.starts_with('>');
                            let mut parts: Vec<String> = Vec::new();
                            let mut j = i + 1;
                            while j < lines.len() {
                                let next = lines[j];
                                if next.trim().is_empty() {
                                    parts.push(String::new());
                                    j += 1;
                                    continue;
                                }
                                if !(next.starts_with(' ') || next.starts_with('\t')) {
                                    break;
                                }
                                parts.push(next.trim().to_string());
                                j += 1;
                            }
                            full = if folded {
                                parts
                                    .join(" ")
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            } else {
                                parts.join("\n").trim().to_string()
                            };
                            i = j;
                        } else {
                            if full.len() >= 2
                                && ((full.starts_with('"') && full.ends_with('"'))
                                    || (full.starts_with('\'') && full.ends_with('\'')))
                            {
                                full = full[1..full.len() - 1].to_string();
                            }
                            i += 1;
                        }
                        if key == "name" && !full.trim().is_empty() {
                            name = full.trim().to_string();
                        } else if key == "description" && !full.trim().is_empty() {
                            description = full.trim().to_string();
                        }
                    } else {
                        i += 1;
                    }
                }
            }
        }
    }
    if name.is_empty() {
        name = fallback_name.to_string();
    }
    if description.is_empty() {
        // First meaningful non-heading paragraph of the body.
        let mut para: Vec<&str> = Vec::new();
        for line in body.lines() {
            let t = line.trim();
            if t.is_empty() {
                if !para.is_empty() {
                    break;
                }
                continue;
            }
            if t.starts_with('#') && para.is_empty() {
                continue;
            }
            if t.starts_with("```") {
                break;
            }
            para.push(t);
            if para.len() >= 2 {
                break;
            }
        }
        description = collapse_ws(&para.join(" "));
    }
    (
        truncate_chars(&name, 80),
        truncate_chars(&description, 320),
        body,
    )
}

fn list_bundled_files(dir: &Path, current: &Path, out: &mut Vec<String>, limit: usize) {
    if out.len() >= limit {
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
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if matches!(name.as_str(), "node_modules" | ".git") {
                continue;
            }
            list_bundled_files(dir, &p, out, limit);
        } else if ft.is_file() {
            let rel = p
                .strip_prefix(dir)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            if rel.eq_ignore_ascii_case("SKILL.md") {
                continue;
            }
            out.push(rel);
        }
    }
}

fn collect_skill_dirs(root: &Path, depth: usize, out: &mut Vec<PathBuf>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    if root.join("SKILL.md").is_file() {
        out.push(root.to_path_buf());
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(rd) = fs::read_dir(root) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for e in entries {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') && name != ".agents" && name != ".claude" && name != ".opencode" {
            continue;
        }
        if !p.is_dir() || name == "node_modules" || name == ".git" {
            continue;
        }
        collect_skill_dirs(&p, depth - 1, out, limit);
    }
}

fn load_skill_from_dir(dir: &Path, source: &str) -> Option<Value> {
    let skill_file = dir.join("SKILL.md");
    let meta = fs::metadata(&skill_file).ok()?;
    if meta.len() > 1_000_000 {
        return None;
    }
    let text = fs::read_to_string(&skill_file).ok()?;
    let fallback = dir.file_name().and_then(|s| s.to_str()).unwrap_or("skill");
    let (name, description, instructions) = parse_skill_markdown(&text, fallback);
    if name.trim().is_empty() || instructions.trim().is_empty() {
        return None;
    }
    let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let id = canon.to_string_lossy().to_string();
    let mut files: Vec<String> = Vec::new();
    list_bundled_files(&canon, &canon, &mut files, 60);
    Some(json!({
        "id": id,
        "name": name,
        "description": description,
        "instructions": instructions,
        "enabled": true,
        "source": source,
        "dir": id,
        "files": files,
        "editable": source == "theta",
    }))
}

/// Discover skills for a workspace. Disabled skills are still listed (with
/// enabled=false) so the settings UI can toggle them back on.
pub fn discover_skills(
    workspace: &str,
    disabled: &[String],
    custom_dirs: &[String],
    hidden_names: &[String],
) -> Vec<Value> {
    let roots = skill_roots(workspace, custom_dirs);
    let hidden: HashSet<String> = hidden_names
        .iter()
        .map(|h| h.trim().to_lowercase())
        .collect();
    let mut result: Vec<Value> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    for (root, source) in roots {
        let mut dirs: Vec<PathBuf> = Vec::new();
        collect_skill_dirs(&root, 3, &mut dirs, 200);
        for dir in dirs {
            let canon = fs::canonicalize(&dir).unwrap_or(dir.clone());
            let key = canon.to_string_lossy().to_string();
            if seen_paths.contains(&key) {
                continue;
            }
            if let Some(mut skill) = load_skill_from_dir(&canon, source) {
                let lname = skill["name"].as_str().unwrap_or("").to_lowercase();
                if seen_names.contains(&lname) || hidden.contains(&lname) {
                    continue;
                }
                seen_names.insert(lname);
                seen_paths.insert(key.clone());
                let enabled = !disabled.iter().any(|d| d == &key);
                skill["enabled"] = json!(enabled);
                result.push(skill);
            }
        }
    }
    result.sort_by(|a, b| {
        a["name"]
            .as_str()
            .unwrap_or("")
            .to_lowercase()
            .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
    });
    result
}

pub fn enabled_skills_for(workspace: &str) -> Vec<Value> {
    let (disabled, custom_dirs, hidden) = store::get_skill_settings();
    discover_skills(workspace, &disabled, &custom_dirs, &hidden)
        .into_iter()
        .filter(|s| s["enabled"].as_bool().unwrap_or(true))
        .collect()
}

/// List every archived (deleted) skill with the same metadata shape as active
/// skills, so the UI can search them and install any of them with one click.
pub fn list_archived_skills() -> Vec<Value> {
    let root = archive_dir();
    let _ = fs::create_dir_all(&root);
    let mut dirs: Vec<PathBuf> = Vec::new();
    collect_skill_dirs(&root, 3, &mut dirs, 300);
    let mut out: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for dir in dirs {
        let canon = fs::canonicalize(&dir).unwrap_or(dir);
        if let Some(mut skill) = load_skill_from_dir(&canon, "archive") {
            let key = skill["id"].as_str().unwrap_or("").to_string();
            let name = skill["name"].as_str().unwrap_or("").to_lowercase();
            if seen.contains(&key) || seen.contains(&name) {
                continue;
            }
            seen.insert(key);
            seen.insert(name);
            skill["editable"] = json!(false);
            skill["enabled"] = json!(true);
            out.push(skill);
        }
    }
    out.sort_by(|a, b| {
        a["name"]
            .as_str()
            .unwrap_or("")
            .to_lowercase()
            .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
    });
    out
}

pub fn get_skills_by_ids(ids: &[String], workspace: &str) -> Vec<Value> {
    if ids.is_empty() {
        return vec![];
    }
    enabled_skills_for(workspace)
        .into_iter()
        .filter(|s| {
            s["id"]
                .as_str()
                .map(|id| ids.iter().any(|x| x == id))
                .unwrap_or(false)
        })
        .collect()
}

pub fn read_skill_file(skill: &Value, file: &str) -> Result<String, String> {
    let dir = PathBuf::from(skill["dir"].as_str().unwrap_or(""));
    let root = fs::canonicalize(&dir).map_err(|_| "Папка навыка недоступна.".to_string())?;
    let clean = file.trim().replace('\\', "/");
    let rel = clean.trim_start_matches('/');
    if rel
        .split('/')
        .any(|seg| seg == ".." || seg.is_empty() && clean.len() > 1)
    {
        return Err("Путь выходит за пределы папки навыка.".into());
    }
    let target = root.join(rel);
    let canon = fs::canonicalize(&target).map_err(|_| format!("Файл навыка не найден: {file}"))?;
    if !canon.starts_with(&root) {
        return Err("Путь выходит за пределы папки навыка.".into());
    }
    let meta = fs::metadata(&canon).map_err(|e| e.to_string())?;
    if meta.is_dir() {
        return Err("Это папка. Укажи файл внутри неё.".into());
    }
    if meta.len() > 2_000_000 {
        return Err("Файл навыка слишком большой (максимум 2 МБ).".into());
    }
    let buf = fs::read(&canon).map_err(|e| e.to_string())?;
    if buf.iter().take(8000).any(|b| *b == 0) {
        return Err("Бинарный файл — чтение текстом невозможно.".into());
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    Ok(truncate_chars(&text, 42_000))
}

// ---------------------------------------------------------------------------
// CRUD in Theta's own skills folder

pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for c in name.trim().to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
        if out.chars().count() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "skill".into()
    } else {
        trimmed
    }
}

fn unique_skill_dir(root: &Path, name: &str) -> PathBuf {
    let base = slugify(name);
    let mut dir = root.join(&base);
    let mut n = 2;
    while dir.exists() {
        dir = root.join(format!("{base}-{n}"));
        n += 1;
    }
    dir
}

fn render_skill_md(name: &str, description: &str, instructions: &str) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("name: {}\n", name.replace('\n', " ")));
    if !description.trim().is_empty() {
        out.push_str(&format!(
            "description: {}\n",
            description.replace('\n', " ")
        ));
    }
    out.push_str("---\n\n");
    out.push_str(instructions.trim());
    out.push('\n');
    out
}

fn validate_skill_input(input: &Value) -> Result<(String, String, String), String> {
    if !input.is_object() {
        return Err("Некорректные данные навыка.".into());
    }
    let name = collapse_ws(input.get("name").and_then(|v| v.as_str()).unwrap_or(""));
    let name = truncate_chars(&name, 80);
    if name.is_empty() {
        return Err("Укажите название навыка.".into());
    }
    if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Err("Название навыка не должно содержать символы / \\ : * ? \" < > |.".into());
    }
    let description = truncate_chars(
        &collapse_ws(
            input
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        ),
        320,
    );
    let instructions = truncate_chars(
        input
            .get("instructions")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim(),
        60_000,
    );
    if instructions.is_empty() {
        return Err("Добавьте инструкции навыка (тело SKILL.md).".into());
    }
    Ok((name, description, instructions))
}

pub fn create_skill(input: &Value) -> Result<Value, String> {
    let (name, description, instructions) = validate_skill_input(input)?;
    let root = theta_skills_dir();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let dir = unique_skill_dir(&root, &name);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(
        dir.join("SKILL.md"),
        render_skill_md(&name, &description, &instructions),
    )
    .map_err(|e| e.to_string())?;
    store::unhide_skill_name(&name);
    Ok(store::get_public_settings())
}

fn theta_skill_dir_by_id(id: &str) -> Result<PathBuf, String> {
    let root = fs::canonicalize(theta_skills_dir())
        .map_err(|_| "Папка навыков Theta ещё не создана.".to_string())?;
    let dir = fs::canonicalize(id).map_err(|_| "Навык не найден.".to_string())?;
    if !dir.starts_with(&root) || dir == root {
        return Err("Этот навык находится во внешней папке — его можно отключить или открыть папку, но не редактировать здесь.".into());
    }
    Ok(dir)
}

pub fn update_skill(input: &Value) -> Result<Value, String> {
    let (name, description, instructions) = validate_skill_input(input)?;
    let id = input.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let dir = theta_skill_dir_by_id(id)?;
    if !dir.join("SKILL.md").is_file() {
        return Err("В папке навыка нет файла SKILL.md.".into());
    }
    fs::write(
        dir.join("SKILL.md"),
        render_skill_md(&name, &description, &instructions),
    )
    .map_err(|e| e.to_string())?;
    store::unhide_skill_name(&name);
    Ok(store::get_public_settings())
}

fn move_or_copy_dir(src: &Path, dst: &Path) -> Result<(), String> {
    if dst.exists() {
        fs::remove_dir_all(dst).map_err(|e| e.to_string())?;
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_dir_recursive(src, dst)?;
            fs::remove_dir_all(src).map_err(|e| e.to_string())
        }
    }
}

pub fn delete_skill(id: &str) -> Result<Value, String> {
    let settings = store::get_public_settings();
    let skill = settings["skills"]
        .as_array()
        .and_then(|arr| arr.iter().find(|s| s["id"] == id).cloned())
        .ok_or_else(|| "Навык не найден.".to_string())?;
    let name = skill["name"].as_str().unwrap_or("skill").to_string();
    let dir = fs::canonicalize(id).map_err(|_| "Папка навыка недоступна.".to_string())?;
    if !dir.join("SKILL.md").is_file() {
        return Err("В папке навыка нет файла SKILL.md.".into());
    }
    let archive = archive_dir();
    fs::create_dir_all(&archive).map_err(|e| e.to_string())?;
    let dest = archive.join(slugify(&name));
    // Move Theta-owned folders into the archive; snapshot external skills
    // (project/global/custom folders stay untouched on disk).
    let theta_root = fs::canonicalize(theta_skills_dir()).ok();
    let inside_theta = theta_root.map(|r| dir.starts_with(&r)).unwrap_or(false);
    if inside_theta {
        move_or_copy_dir(&dir, &dest)?;
    } else {
        if dest.exists() {
            fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
        }
        copy_dir_recursive(&dir, &dest)?;
    }
    store::hide_skill_name(&name);
    store::remove_disabled_skill(id);
    Ok(store::get_public_settings())
}

pub fn install_archived_skill(id: &str) -> Result<Value, String> {
    let archive = archive_dir();
    let archive_root =
        fs::canonicalize(&archive).map_err(|_| "Архив навыков пока пуст.".to_string())?;
    let src = fs::canonicalize(id).map_err(|_| "Навык в архиве не найден.".to_string())?;
    if !src.starts_with(&archive_root) || src == archive_root {
        return Err("Навык в архиве не найден.".into());
    }
    if !src.join("SKILL.md").is_file() {
        return Err("В архиве нет файла SKILL.md.".into());
    }
    let text = fs::read_to_string(src.join("SKILL.md")).map_err(|e| e.to_string())?;
    let fallback = src.file_name().and_then(|s| s.to_str()).unwrap_or("skill");
    let (name, _, _) = parse_skill_markdown(&text, fallback);
    let root = theta_skills_dir();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let dest = unique_skill_dir(&root, &name);
    move_or_copy_dir(&src, &dest)?;
    store::unhide_skill_name(&name);
    store::unhide_skill_name(fallback);
    store::remove_disabled_skill(dest.to_string_lossy().as_ref());
    Ok(store::get_public_settings())
}

pub fn toggle_skill(id: &str, enabled: bool) -> Result<Value, String> {
    let settings = store::get_public_settings();
    let exists = settings["skills"]
        .as_array()
        .map(|arr| arr.iter().any(|s| s["id"] == id))
        .unwrap_or(false);
    if !exists {
        return Err("Навык не найден.".into());
    }
    store::set_skill_enabled(id, enabled);
    Ok(store::get_public_settings())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(name_str.as_ref(), "node_modules" | ".git") {
            continue;
        }
        let p = entry.path();
        let target = dst.join(&name);
        let ft = entry.file_type().map_err(|e| e.to_string())?;
        if ft.is_dir() {
            copy_dir_recursive(&p, &target)?;
        } else if ft.is_file() {
            fs::copy(&p, &target).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn import_skill_folder(picked: &Path) -> Result<Value, String> {
    let skill_file = picked.join("SKILL.md");
    if !skill_file.is_file() {
        return Err("В выбранной папке нет файла SKILL.md. Выберите папку навыка целиком.".into());
    }
    let text = fs::read_to_string(&skill_file).map_err(|e| e.to_string())?;
    let fallback = picked
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("skill");
    let (name, _, _) = parse_skill_markdown(&text, fallback);
    let root = theta_skills_dir();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let dest = unique_skill_dir(&root, &name);
    let canon_picked = fs::canonicalize(picked).unwrap_or_else(|_| picked.to_path_buf());
    let canon_root = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    if canon_picked.starts_with(&canon_root) {
        return Err("Эта папка уже находится внутри папки навыков Theta.".into());
    }
    copy_dir_recursive(&canon_picked, &dest)?;
    store::unhide_skill_name(&name);
    Ok(
        json!({ "settings": store::get_public_settings(), "imported": true, "message": format!("Навык «{name}» импортирован в папку Theta.") }),
    )
}

pub fn add_skill_dir(picked: &Path) -> Result<Value, String> {
    if !picked.is_dir() {
        return Err("Папка недоступна.".into());
    }
    let canon = fs::canonicalize(picked).unwrap_or_else(|_| picked.to_path_buf());
    let dir = canon.to_string_lossy().to_string();
    let has_any = canon.join("SKILL.md").is_file() || {
        fs::read_dir(&canon)
            .map(|rd| rd.flatten().any(|e| e.path().join("SKILL.md").is_file()))
            .unwrap_or(false)
    };
    if !has_any {
        return Err("В папке не найдено ни одного навыка (SKILL.md). Укажите папку с навыками или папку навыка.".into());
    }
    store::add_custom_skill_dir(&dir);
    Ok(
        json!({ "settings": store::get_public_settings(), "added": true, "message": "Папка навыков добавлена." }),
    )
}

pub fn remove_skill_dir(dir: &str) -> Value {
    store::remove_custom_skill_dir(dir);
    store::get_public_settings()
}

pub fn open_skill_dir(dir: Option<&str>) -> Result<(), String> {
    let target = match dir.filter(|d| !d.trim().is_empty()) {
        Some(d) => PathBuf::from(d),
        None => {
            let root = theta_skills_dir();
            let _ = fs::create_dir_all(&root);
            root
        }
    };
    if !target.is_dir() {
        return Err("Папка навыка не найдена.".into());
    }
    std::process::Command::new("explorer.exe")
        .arg(&target)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn _now() -> i64 {
    now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontmatter_and_folded_description() {
        let md = "---\nname: release-check\ndescription: >\n  Checks build\n  and tests\n---\n\n# Body\nStep 1";
        let (name, desc, body) = parse_skill_markdown(md, "fallback");
        assert_eq!(name, "release-check");
        assert_eq!(desc, "Checks build and tests");
        assert_eq!(body, "# Body\nStep 1");
    }

    #[test]
    fn parses_literal_block_and_quoted_values() {
        let md = "---\nname: \"my-skill\"\ndescription: |\n  First line\n  Second line\n---\nBody";
        let (name, desc, body) = parse_skill_markdown(md, "fallback");
        assert_eq!(name, "my-skill");
        assert_eq!(desc, "First line\nSecond line");
        assert_eq!(body, "Body");
    }

    #[test]
    fn falls_back_to_folder_name_and_first_paragraph() {
        let (name, desc, body) =
            parse_skill_markdown("# Title\n\nFirst line\nsecond line.\n\nMore", "folder");
        assert_eq!(name, "folder");
        assert_eq!(desc, "First line second line.");
        assert!(body.contains("More"));
    }

    #[test]
    fn slugifies_skill_names_safely() {
        assert_eq!(slugify("My Skill!"), "my-skill");
        assert_eq!(slugify("  ---  "), "skill");
        assert_eq!(slugify("Отчёт 2026"), "отчёт-2026");
    }

    #[test]
    fn rejects_path_traversal_in_bundled_reader() {
        let dir = std::env::temp_dir().join(format!("theta-skill-test-{}", now_ms()));
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(dir.join("SKILL.md"), "---\nname: x\n---\nBody");
        let skill = json!({ "dir": dir.to_string_lossy(), "name": "x" });
        assert!(read_skill_file(&skill, "../outside.txt").is_err());
        assert!(read_skill_file(&skill, "SKILL.md").is_ok());
        let _ = fs::remove_dir_all(&dir);
    }
}
