use crate::models::{RecordActivityPayload, SetGoalPayload};
use crate::state::{ApiError, AppState, extract_request_user};
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::OnceLock;

#[derive(Deserialize, Default)]
pub struct ActivityOverviewQuery {
    pub days: Option<i64>,
    pub today: Option<String>,
    pub user: Option<String>,
}

#[derive(Deserialize)]
pub struct ActivityDayQuery {
    pub date: String,
    pub user: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct UserOnlyQuery {
    pub user: Option<String>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/activity/record", post(record_activity))
        .route("/api/activity", get(get_activity_overview))
        .route("/api/activity/day", get(get_activity_for_date))
        .route("/api/activity/goal", get(get_user_goal).put(set_user_goal))
}

async fn record_activity(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<RecordActivityPayload>,
) -> Result<Json<Value>, ApiError> {
    if payload.book_id.is_empty() {
        return Err(ApiError::bad_request("book_id is required"));
    }
    let user = extract_request_user(&headers, q.user.as_deref());
    let date_str = payload
        .date
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| Utc::now().format("%Y-%m-%d").to_string());

    let record = state.db.record_reading_activity(
        &user,
        &date_str,
        &payload.book_id,
        &payload.pages,
        payload.reading_time_seconds,
    );
    Ok(Json(json!({ "status": "ok", "record": record })))
}

async fn get_activity_overview(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ActivityOverviewQuery>,
) -> Result<Json<Value>, ApiError> {
    let days = q.days.unwrap_or(365);
    if !(7..=730).contains(&days) {
        return Err(ApiError::bad_request("days must be between 7 and 730"));
    }
    let user = extract_request_user(&headers, q.user.as_deref());
    let today_str = q
        .today
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| Utc::now().format("%Y-%m-%d").to_string());

    let stats = state.db.get_reading_stats(&user, Some(&today_str));
    let history = state.db.get_reading_activity_history(&user, days);

    Ok(Json(json!({
        "status": "ok",
        "stats": stats,
        "history": history
    })))
}

async fn get_activity_for_date(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ActivityDayQuery>,
) -> Result<Json<Value>, ApiError> {
    static DATE_RE: OnceLock<Regex> = OnceLock::new();
    let re = DATE_RE.get_or_init(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap());
    if !re.is_match(&q.date) {
        return Err(ApiError::bad_request("date must match YYYY-MM-DD"));
    }
    let user = extract_request_user(&headers, q.user.as_deref());
    let details = state.db.get_activity_details_for_date(&user, &q.date);
    Ok(Json(json!({
        "status": "ok",
        "date": q.date,
        "books": details
    })))
}

async fn get_user_goal(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
) -> Json<Value> {
    let user = extract_request_user(&headers, q.user.as_deref());
    let goal = state.db.get_daily_goal(&user);
    Json(json!({ "status": "ok", "daily_pages_goal": goal }))
}

async fn set_user_goal(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<SetGoalPayload>,
) -> Json<Value> {
    let user = extract_request_user(&headers, q.user.as_deref());
    let updated = state.db.set_daily_goal(&user, payload.daily_pages_goal);
    Json(json!({ "status": "ok", "daily_pages_goal": updated }))
}
