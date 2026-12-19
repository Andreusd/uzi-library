use crate::models::TranslatePayload;
use crate::state::{ApiError, AppState};
use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub struct DefineQuery {
    pub word: String,
    pub lang: Option<String>,
}

#[derive(Deserialize)]
pub struct TranslateQuery {
    pub text: String,
    pub target: Option<String>,
    pub source: Option<String>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/lookup/define", get(define_word))
        .route(
            "/api/lookup/translate",
            get(translate_text_get).post(translate_text_post),
        )
}

async fn define_word(
    State(state): State<AppState>,
    Query(q): Query<DefineQuery>,
) -> Result<Json<Value>, ApiError> {
    let trimmed = q.word.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("Word parameter cannot be empty"));
    }
    let lang = q.lang.as_deref().unwrap_or("en");
    Ok(Json(state.lookup_mgr.define_word(trimmed, lang).await))
}

async fn translate_text_post(
    State(state): State<AppState>,
    Json(payload): Json<TranslatePayload>,
) -> Result<Json<Value>, ApiError> {
    let trimmed = payload.text.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("Text cannot be empty"));
    }
    let target = payload.target_lang.as_deref().unwrap_or("pt");
    let source = payload.source_lang.as_deref().unwrap_or("auto");
    Ok(Json(
        state.lookup_mgr.translate_text(trimmed, target, source).await,
    ))
}

async fn translate_text_get(
    State(state): State<AppState>,
    Query(q): Query<TranslateQuery>,
) -> Result<Json<Value>, ApiError> {
    let trimmed = q.text.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("Text parameter cannot be empty"));
    }
    let target = q.target.as_deref().unwrap_or("pt");
    let source = q.source.as_deref().unwrap_or("auto");
    Ok(Json(
        state.lookup_mgr.translate_text(trimmed, target, source).await,
    ))
}
