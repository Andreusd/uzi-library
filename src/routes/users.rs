use crate::db::normalize_username;
use crate::models::{UserPayload, UserProfile};
use crate::state::{ApiError, AppState, extract_request_user};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::routing::{delete, get};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default)]
pub struct UserQuery {
    pub user: Option<String>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/users", get(list_users).post(register_user))
        .route("/api/users/current", get(get_current_user_profile))
        .route("/api/users/{username}", delete(delete_user))
}

async fn list_users(State(state): State<AppState>) -> Json<Value> {
    let users: Vec<UserProfile> = state.db.get_users().into_iter().map(Into::into).collect();
    Json(json!({ "users": users }))
}

async fn register_user(
    State(state): State<AppState>,
    Json(payload): Json<UserPayload>,
) -> Result<Json<Value>, ApiError> {
    let clean = payload.username.trim();
    if clean.is_empty() {
        return Err(ApiError::bad_request("Username cannot be empty"));
    }
    let (slug, display) = normalize_username(Some(clean));
    let profile: UserProfile = state.db.touch_user(&slug, &display).into();
    let users: Vec<UserProfile> = state.db.get_users().into_iter().map(Into::into).collect();
    Ok(Json(json!({
        "status": "ok",
        "user": profile,
        "users": users
    })))
}

async fn get_current_user_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserQuery>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let (slug, display) = normalize_username(Some(&raw_user));
    let profile: UserProfile = state.db.touch_user(&slug, &display).into();
    Json(json!({ "user": profile }))
}

async fn delete_user(
    State(state): State<AppState>,
    Path(username): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let clean = username.trim();
    if clean.is_empty() {
        return Err(ApiError::bad_request("Username cannot be empty"));
    }
    let (slug, _) = normalize_username(Some(clean));
    let success = state.db.delete_user(&slug);
    let users: Vec<UserProfile> = state.db.get_users().into_iter().map(Into::into).collect();
    Ok(Json(json!({
        "status": if success { "ok" } else { "not_found" },
        "deleted": clean,
        "users": users
    })))
}
