use crate::models::{
    AnnotationPayload, CreateTagPayload, SetBookTagsPayload, ToggleBookTagPayload,
    UpdateAnnotationPayload, UpdateTagPayload,
};
use crate::state::{ApiError, AppState, extract_request_user};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Deserialize, Default)]
pub struct TagQuery {
    pub library_id: Option<String>,
    pub user: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct UserOnlyQuery {
    pub user: Option<String>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/tags", get(list_tags).post(create_tag))
        .route("/api/tags/{tag_id}", put(update_tag).delete(delete_tag))
        .route(
            "/api/books/{book_id}/tags",
            get(get_book_tags).post(set_book_tags),
        )
        .route("/api/books/{book_id}/tags/toggle", post(toggle_book_tag))
        .route("/api/annotations/{book_id}", get(get_annotations))
        .route("/api/annotations", post(create_annotation))
        .route(
            "/api/annotations/{book_id}/{annotation_id}",
            put(update_annotation).delete(delete_annotation),
        )
}

async fn list_tags(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TagQuery>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    let lib_val = q.library_id.as_deref().map(str::trim).filter(|s| !s.is_empty());

    let tags = if let Some(lid) = lib_val {
        let lib_books = state.scanner.get_books(None, Some(lid), false);
        let book_ids: HashSet<String> = lib_books.into_iter().map(|b| b.id).collect();
        state.db.get_tags(&user_slug, Some(lid), Some(&book_ids))
    } else {
        state.db.get_tags(&user_slug, None, None)
    };

    Json(json!({ "tags": tags }))
}

async fn create_tag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<CreateTagPayload>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    let clean = payload.name.trim();
    if clean.is_empty() {
        return Err(ApiError::bad_request("Tag name cannot be empty"));
    }
    let lib_id = payload
        .library_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default");
    let color = payload.color.as_deref().unwrap_or("amber");
    let tag = state
        .db
        .create_tag(&user_slug, clean, color, Some(lib_id))
        .map_err(ApiError::bad_request)?;
    let tags = state.db.get_tags(&user_slug, Some(lib_id), None);
    Ok(Json(json!({ "status": "ok", "tag": tag, "tags": tags })))
}

async fn update_tag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(tag_id): Path<String>,
    Query(q): Query<TagQuery>,
    Json(payload): Json<UpdateTagPayload>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    let existing = state.db.get_tag(&user_slug, &tag_id);
    let tag = state
        .db
        .update_tag(
            &user_slug,
            &tag_id,
            payload.name.as_deref(),
            payload.color.as_deref(),
        )
        .ok_or_else(|| ApiError::not_found("Tag not found"))?;
    let lib_val = q
        .library_id
        .as_deref()
        .or_else(|| existing.as_ref().map(|t| t.library_id.as_str()));
    let tags = state.db.get_tags(&user_slug, lib_val, None);
    Ok(Json(json!({ "status": "ok", "tag": tag, "tags": tags })))
}

async fn delete_tag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(tag_id): Path<String>,
    Query(q): Query<TagQuery>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    let existing = state.db.get_tag(&user_slug, &tag_id);
    let lib_val = q
        .library_id
        .as_deref()
        .or_else(|| existing.as_ref().map(|t| t.library_id.as_str()));
    if !state.db.delete_tag(&user_slug, &tag_id) {
        return Err(ApiError::not_found("Tag not found"));
    }
    let tags = state.db.get_tags(&user_slug, lib_val, None);
    Ok(Json(json!({ "status": "ok", "tags": tags })))
}

async fn get_book_tags(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    Query(q): Query<UserOnlyQuery>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    Json(json!({ "tags": state.db.get_book_tags(&user_slug, &book_id) }))
}

async fn set_book_tags(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<SetBookTagsPayload>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    if state.scanner.find_book(&book_id, None).is_none() {
        return Err(ApiError::not_found("Book not found"));
    }
    let tags = state.db.set_book_tags(&user_slug, &book_id, &payload.tag_ids);
    Ok(Json(json!({
        "status": "ok",
        "book_id": book_id,
        "tags": tags
    })))
}

async fn toggle_book_tag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<ToggleBookTagPayload>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    if state.scanner.find_book(&book_id, None).is_none() {
        return Err(ApiError::not_found("Book not found"));
    }
    let is_assigned = state.db.toggle_book_tag(&user_slug, &book_id, &payload.tag_id);
    Ok(Json(json!({
        "status": "ok",
        "book_id": book_id,
        "tag_id": payload.tag_id,
        "is_assigned": is_assigned,
        "tags": state.db.get_book_tags(&user_slug, &book_id)
    })))
}

// --- Annotations ---

async fn get_annotations(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    Query(q): Query<UserOnlyQuery>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    Json(json!({ "annotations": state.db.get_annotations(&user_slug, &book_id) }))
}

async fn create_annotation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<AnnotationPayload>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    let rec = state.db.add_annotation(
        &user_slug,
        &payload.book_id,
        payload.page.unwrap_or(1),
        payload.cfi.as_deref(),
        payload.chapter.as_deref(),
        &payload.text,
        &payload.color,
        payload.comment.as_deref().unwrap_or(""),
        payload.rects.unwrap_or_default(),
    );
    Json(json!({ "status": "ok", "annotation": rec }))
}

async fn update_annotation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((book_id, annotation_id)): Path<(String, String)>,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<UpdateAnnotationPayload>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    let rec = state
        .db
        .update_annotation(
            &user_slug,
            &book_id,
            &annotation_id,
            payload.comment.as_deref(),
            payload.color.as_deref(),
        )
        .ok_or_else(|| ApiError::not_found("Annotation not found"))?;
    Ok(Json(json!({ "status": "ok", "annotation": rec })))
}

async fn delete_annotation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((book_id, annotation_id)): Path<(String, String)>,
    Query(q): Query<UserOnlyQuery>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    if !state
        .db
        .delete_annotation(&user_slug, &book_id, &annotation_id)
    {
        return Err(ApiError::not_found("Annotation not found"));
    }
    Ok(Json(json!({ "status": "ok" })))
}
