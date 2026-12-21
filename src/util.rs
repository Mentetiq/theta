use chrono::Utc;
use uuid::Uuid;

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

pub fn date_ymd() -> String {
    Utc::now().format("%Y-%m-%d").to_string()
}

pub fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

pub fn home_dir() -> String {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string())
}

pub fn app_data_dir() -> String {
    if let Ok(v) = std::env::var("THETA_USER_DATA") {
        if !v.trim().is_empty() {
            return v.trim().to_string();
        }
    }
    let base = std::env::var("APPDATA").unwrap_or_else(|_| home_dir());
    format!("{}\\Theta", base)
}

pub fn valid_dir(p: &str) -> bool {
    std::path::Path::new(p).is_dir()
}

pub fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}
