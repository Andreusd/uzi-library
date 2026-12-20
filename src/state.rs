use crate::ai::AiManager;
use crate::auth::AuthManager;
use crate::covers::CoverManager;
use crate::db::Database;
use crate::lookup::LookupManager;
use crate::scanner::LibraryScanner;
use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Database>,
    pub scanner: Arc<LibraryScanner>,
    pub cover_mgr: Arc<CoverManager>,
    pub lookup_mgr: Arc<LookupManager>,
    pub ai_mgr: Arc<AiManager>,
    pub http_client: reqwest::Client,
    pub project_root: PathBuf,
    pub client_dist: PathBuf,
    pub tts_cache_dir: PathBuf,
    pub auth: Arc<AuthManager>,
    pub require_pin: bool,
    pub tls_enabled: bool,
    pub last_activity: Arc<AtomicU64>,
    pub tray_notify: Arc<Notify>,
}

impl AppState {
    pub fn record_activity(&self) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let prev = self.last_activity.swap(now, Ordering::Relaxed);
        // Only wake the tray task if we were idle (or first activity) to avoid spamming notifications
        if now.saturating_sub(prev) >= 60 || prev == 0 {
            self.tray_notify.notify_one();
        }
    }

    pub fn is_active(&self, timeout_secs: u64) -> bool {
        let last = self.last_activity.load(Ordering::Relaxed);
        if last == 0 {
            return false;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        now.saturating_sub(last) < timeout_secs
    }
}

pub struct ApiError {
    pub status: StatusCode,
    pub detail: String,
}

impl ApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            detail: msg.into(),
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            detail: msg.into(),
        }
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            detail: msg.into(),
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            detail: msg.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "detail": self.detail }))).into_response()
    }
}

/// Parses cookies from the HTTP `Cookie` header.
pub fn parse_cookies(headers: &HeaderMap) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for val in headers.get_all(axum::http::header::COOKIE) {
        if let Ok(s) = val.to_str() {
            for pair in s.split(';') {
                if let Some((k, v)) = pair.split_once('=') {
                    let key = k.trim();
                    let val = v.trim().trim_matches('"');
                    if !key.is_empty() {
                        map.insert(key.to_string(), val.to_string());
                    }
                }
            }
        }
    }
    map
}

/// Extracts requesting username from `X-User` header, `?user=` query param, or `uzi_user`/`user` cookie.
pub fn extract_request_user(headers: &HeaderMap, query_user: Option<&str>) -> String {
    if let Some(v) = headers.get("x-user").and_then(|h| h.to_str().ok()) {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Some(q) = query_user {
        let trimmed = q.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let cookies = parse_cookies(headers);
    if let Some(u) = cookies.get("uzi_user").or_else(|| cookies.get("user")) {
        let trimmed = u.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "default".to_string()
}
