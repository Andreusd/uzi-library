use crate::models::{
    AddLibraryPayload, DisplaySettingsPayload, PathValidation, SetActiveLibraryPayload,
    SettingsPayload, UpdateLibraryPayload, ValidatePathPayload,
};
use crate::scanner::validate_path;
use crate::state::{ApiError, AppState};
use axum::extract::{Path, Query, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default)]
pub struct LibraryIdQuery {
    pub library_id: Option<String>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/libraries", get(list_libraries).post(add_library))
        .route("/api/libraries/rescan", post(rescan_all_libraries))
        .route("/api/libraries/{library_id}/rescan", post(rescan_one_library))
        .route("/api/libraries/active", post(set_active_library))
        .route(
            "/api/libraries/{library_id}",
            put(update_library).delete(delete_library),
        )
        .route("/api/settings", get(get_settings).post(save_settings))
        .route("/api/settings/display", post(update_display_settings))
        .route("/api/settings/validate", post(validate_settings_path))
}

async fn list_libraries(
    State(state): State<AppState>,
    Query(q): Query<LibraryIdQuery>,
) -> Json<Value> {
    let libs = state.scanner.get_libraries();
    let mut results = Vec::with_capacity(libs.len());

    for lib in libs {
        let val = validate_path(&lib.path);
        let mut sample_covers: Vec<String> = Vec::new();
        let (folder_count, book_count) = if val.valid {
            let books = state.scanner.get_books(None, Some(&lib.id), false);
            sample_covers = books
                .iter()
                .take(4)
                .map(|b| format!("/api/cover/{}", b.id))
                .collect();
            let folders = state.scanner.get_folders(Some(&lib.id), false);
            (folders.len(), books.len())
        } else {
            (val.folder_count, val.book_count)
        };

        let is_active = q
            .library_id
            .as_deref()
            .map(|lid| lid == lib.id)
            .unwrap_or(false);

        results.push(json!({
            "id": lib.id,
            "name": lib.name,
            "path": lib.path,
            "is_active": is_active,
            "folder_count": folder_count,
            "book_count": book_count,
            "valid": val.valid,
            "error": val.error,
            "sample_covers": sample_covers,
        }));
    }

    Json(json!({
        "libraries": results,
        "active_library_id": q.library_id.unwrap_or_default()
    }))
}

async fn rescan_all_libraries(State(state): State<AppState>) -> Json<Value> {
    do_rescan(&state, None).await
}

async fn rescan_one_library(
    State(state): State<AppState>,
    Path(library_id): Path<String>,
) -> Json<Value> {
    do_rescan(&state, Some(&library_id)).await
}

async fn do_rescan(state: &AppState, library_id: Option<&str>) -> Json<Value> {
    let stats = state.scanner.rescan_library(library_id);
    let books = state.scanner.get_books(None, library_id, false);
    state.cover_mgr.pre_cache_all(books.clone());
    let folders = state.scanner.get_folders(library_id, false);
    let lib_id_out = library_id
        .map(String::from)
        .unwrap_or_else(|| state.scanner.get_active_library_id());

    Json(json!({
        "status": "ok",
        "stats": stats,
        "library_id": lib_id_out,
        "folders_count": folders.len(),
        "books_count": books.len()
    }))
}

async fn add_library(
    State(state): State<AppState>,
    Json(payload): Json<AddLibraryPayload>,
) -> Result<Json<Value>, ApiError> {
    let val = validate_path(&payload.path);
    if !val.valid {
        return Err(ApiError::bad_request(format!(
            "Invalid folder path: {}",
            val.error.as_deref().unwrap_or("unknown")
        )));
    }

    let new_lib = state.scanner.add_library(
        &payload.name,
        &payload.path,
        payload.set_active.unwrap_or(false),
    );
    state.scanner.invalidate_cache(Some(&new_lib.id));
    let new_books = state.scanner.get_books(None, Some(&new_lib.id), false);
    state.cover_mgr.pre_cache_all(new_books);

    Ok(Json(json!({
        "status": "ok",
        "library": new_lib,
        "libraries": state.scanner.get_libraries(),
        "active_library_id": state.scanner.get_active_library_id()
    })))
}

async fn update_library(
    State(state): State<AppState>,
    Path(library_id): Path<String>,
    Json(payload): Json<UpdateLibraryPayload>,
) -> Result<Json<Value>, ApiError> {
    if let Some(ref p) = payload.path
        && !p.trim().is_empty()
    {
        let val = validate_path(p);
        if !val.valid {
            return Err(ApiError::bad_request(format!(
                "Invalid folder path: {}",
                val.error.as_deref().unwrap_or("unknown")
            )));
        }
    }

    let updated = state
        .scanner
        .update_library(&library_id, payload.name.as_deref(), payload.path.as_deref())
        .ok_or_else(|| ApiError::not_found("Library not found"))?;

    if payload.path.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false) {
        state.scanner.invalidate_cache(Some(&library_id));
        let books = state.scanner.get_books(None, Some(&library_id), false);
        state.cover_mgr.pre_cache_all(books);
    }

    Ok(Json(json!({
        "status": "ok",
        "library": updated,
        "libraries": state.scanner.get_libraries()
    })))
}

async fn delete_library(
    State(state): State<AppState>,
    Path(library_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if !state.scanner.remove_library(&library_id) {
        return Err(ApiError::bad_request(
            "Cannot delete library (not found or only library remaining)",
        ));
    }
    state.scanner.invalidate_cache(Some(&library_id));
    Ok(Json(json!({
        "status": "ok",
        "libraries": state.scanner.get_libraries(),
        "active_library_id": state.scanner.get_active_library_id()
    })))
}

async fn set_active_library(
    State(state): State<AppState>,
    Json(payload): Json<SetActiveLibraryPayload>,
) -> Result<Json<Value>, ApiError> {
    if !state.scanner.set_active_library(&payload.library_id) {
        return Err(ApiError::not_found("Library not found"));
    }
    let books = state
        .scanner
        .get_books(None, Some(&payload.library_id), false);
    state.cover_mgr.pre_cache_all(books);
    Ok(Json(json!({
        "status": "ok",
        "active_library_id": payload.library_id,
        "library": state.scanner.get_active_library()
    })))
}

async fn get_settings(
    State(state): State<AppState>,
    Query(q): Query<LibraryIdQuery>,
) -> Json<Value> {
    let path = q
        .library_id
        .as_deref()
        .and_then(|lid| state.scanner.get_library_by_id(lid))
        .map(|l| l.path)
        .unwrap_or_else(|| state.scanner.get_library_path());

    let validation = if !path.is_empty() {
        validate_path(&path)
    } else {
        PathValidation {
            valid: false,
            exists: false,
            is_dir: false,
            shelf_count: 0,
            folder_count: 0,
            book_count: 0,
            error: Some("path_empty".to_string()),
            normalized_path: String::new(),
        }
    };

    Json(json!({
        "library_path": path,
        "active_library_id": q.library_id.unwrap_or_default(),
        "libraries": state.scanner.get_libraries(),
        "validation": validation,
        "show_file_extension": state.db.get_setting_bool("show_file_extension", true),
        "book_animations": state.db.get_setting_bool("book_animations", true),
    }))
}

async fn update_display_settings(
    State(state): State<AppState>,
    Json(payload): Json<DisplaySettingsPayload>,
) -> Json<Value> {
    let show_ext = match payload.show_file_extension {
        Some(v) => state.db.set_setting_bool("show_file_extension", v),
        None => state.db.get_setting_bool("show_file_extension", true),
    };
    let book_anim = match payload.book_animations {
        Some(v) => state.db.set_setting_bool("book_animations", v),
        None => state.db.get_setting_bool("book_animations", true),
    };
    Json(json!({
        "status": "ok",
        "show_file_extension": show_ext,
        "book_animations": book_anim,
    }))
}

async fn validate_settings_path(Json(payload): Json<ValidatePathPayload>) -> Json<PathValidation> {
    Json(validate_path(&payload.path))
}

async fn save_settings(
    State(state): State<AppState>,
    Json(payload): Json<SettingsPayload>,
) -> Result<Json<Value>, ApiError> {
    let clean = payload.library_path.trim();
    let val = validate_path(clean);
    if !clean.is_empty() && !val.valid {
        return Err(ApiError::bad_request(format!(
            "Invalid folder path: {}",
            val.error.as_deref().unwrap_or("unknown")
        )));
    }
    let saved_path = state.scanner.set_library_path(clean);
    let books = state.scanner.get_books(None, None, false);
    state.cover_mgr.pre_cache_all(books.clone());
    let folders = state.scanner.get_folders(None, false);
    Ok(Json(json!({
        "status": "ok",
        "library_path": saved_path,
        "shelves_count": folders.len(),
        "folders_count": folders.len(),
        "books_count": books.len(),
    })))
}
