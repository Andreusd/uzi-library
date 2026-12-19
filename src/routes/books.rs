use crate::models::{
    Book, NightModePayload, ProgressPayload, ReadingProgress, RenameShelfPayload,
    SetShelfIconPayload, StatusPayload, Tag, ToggleFavoritePayload, ZoomPayload,
};
use crate::pdf;
use crate::scanner::compute_book_id;
use crate::state::{ApiError, AppState, extract_request_user};
use axum::extract::{Multipart, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path as FsPath, PathBuf};
use tokio::io::AsyncWriteExt;
use tower::ServiceExt;
use tower_http::services::ServeFile;

#[derive(Deserialize, Default)]
pub struct LibraryQuery {
    pub library_id: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct ListBooksQuery {
    pub shelf: Option<String>,
    pub folder: Option<String>,
    pub tag: Option<String>,
    pub library_id: Option<String>,
    pub query: Option<String>,
    pub sort: Option<String>,
    pub format: Option<String>,
    pub user: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct LibFormatUserQuery {
    pub library_id: Option<String>,
    pub format: Option<String>,
    pub user: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct UserOnlyQuery {
    pub user: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct CoverQuery {
    pub format: Option<String>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/folders", get(list_folders))
        .route("/api/shelves", get(list_folders))
        .route("/api/folders/rename", post(rename_folder))
        .route("/api/shelves/rename", post(rename_folder))
        .route("/api/folders/icon", post(set_folder_icon))
        .route("/api/shelves/icon", post(set_folder_icon))
        .route("/api/books", get(list_books))
        .route("/api/continue-reading", get(continue_reading))
        .route("/api/read-books", get(read_books))
        .route("/api/progress", post(save_progress))
        .route("/api/book/zoom", post(save_zoom))
        .route("/api/book/night-mode", post(save_night_mode))
        .route("/api/book/status", post(update_book_status))
        .route("/api/books/libraries-map", get(get_books_libraries_map))
        .route("/api/book/{book_id}", get(get_book))
        .route("/api/cover/{book_id}", get(get_cover))
        .route("/api/pdf/{book_id}", get(stream_book_file))
        .route("/api/epub/{book_id}", get(stream_book_file))
        .route("/api/book-file/{book_id}", get(stream_book_file))
        .route("/api/favorites", get(get_favorites))
        .route("/api/favorites/toggle", post(toggle_favorite))
        .route("/api/books/upload", post(upload_book))
}

async fn list_folders(
    State(state): State<AppState>,
    Query(q): Query<LibraryQuery>,
) -> Json<Value> {
    let folders = state.scanner.get_folders(q.library_id.as_deref(), false);
    let total_books: i64 = folders.iter().map(|f| f.book_count).sum();
    let lib_id = q
        .library_id
        .unwrap_or_else(|| state.scanner.get_active_library_id());

    Json(json!({
        "folders": folders,
        "shelves": folders,
        "total_folders": folders.len(),
        "total_shelves": folders.len(),
        "total_books": total_books,
        "library_id": lib_id,
    }))
}

async fn rename_folder(
    State(state): State<AppState>,
    Json(payload): Json<RenameShelfPayload>,
) -> Result<Json<Value>, ApiError> {
    let target_id = payload
        .folder_id
        .as_deref()
        .or(payload.shelf_id.as_deref())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::bad_request("Missing folder_id or shelf_id"))?;

    state.scanner.set_shelf_alias(
        target_id,
        &payload.custom_name,
        payload.library_id.as_deref(),
    );
    let folders = state
        .scanner
        .get_folders(payload.library_id.as_deref(), false);
    let name = state
        .scanner
        .get_shelf_display_name(target_id, payload.library_id.as_deref());

    Ok(Json(json!({
        "status": "ok",
        "folders": folders,
        "shelves": folders,
        "folder_id": target_id,
        "shelf_id": target_id,
        "name": name,
    })))
}

async fn set_folder_icon(
    State(state): State<AppState>,
    Json(payload): Json<SetShelfIconPayload>,
) -> Result<Json<Value>, ApiError> {
    let target_id = payload
        .folder_id
        .as_deref()
        .or(payload.shelf_id.as_deref())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::bad_request("Missing folder_id or shelf_id"))?;

    let icon = state
        .scanner
        .set_shelf_icon(target_id, &payload.icon, payload.library_id.as_deref());
    let folders = state
        .scanner
        .get_folders(payload.library_id.as_deref(), false);

    Ok(Json(json!({
        "status": "ok",
        "folders": folders,
        "shelves": folders,
        "folder_id": target_id,
        "shelf_id": target_id,
        "icon": icon,
    })))
}

fn enrich_book(
    book: &Book,
    progress: Option<ReadingProgress>,
    is_favorite: bool,
    tags: &[Tag],
) -> Map<String, Value> {
    let mut obj = match serde_json::to_value(book) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let prog_val = match progress {
        Some(p) => serde_json::to_value(p).unwrap_or_else(|_| json!({"page": 1, "total_pages": 0, "percent": 0})),
        None => json!({ "page": 1, "total_pages": 0, "percent": 0 }),
    };
    obj.insert("progress".into(), prog_val);
    obj.insert("cover_url".into(), json!(format!("/api/cover/{}", book.id)));
    obj.insert("is_favorite".into(), json!(is_favorite));
    obj.insert("tags".into(), serde_json::to_value(tags).unwrap_or_else(|_| json!([])));
    obj
}

fn maybe_reconcile_progress(
    state: &AppState,
    user_slug: &str,
    book: &Book,
    prog: &mut ReadingProgress,
) {
    let is_epub = book.path.to_lowercase().ends_with(".epub");
    if prog.percent <= 0.0
        && let Some(ref cfi) = prog.cfi
        && !cfi.is_empty()
        && is_epub
    {
        if let Some(est) = state.scanner.estimate_epub_percent(&book.path, cfi)
            && est > 0.0
        {
            prog.percent = est;
            state.db.update_percent(user_slug, &book.id, est);
        }
    } else if prog.cfi.as_deref().map(|s| s.is_empty()).unwrap_or(true)
        && prog.total_pages > 1
        && prog.page > 1
        && prog.status != "not_started"
    {
        let calc_pct = (((prog.page as f64) / (prog.total_pages as f64) * 100.0) * 10.0).round() / 10.0;
        if (prog.percent - calc_pct).abs() > 0.5 {
            prog.percent = calc_pct;
            state.db.update_percent(user_slug, &book.id, calc_pct);
        }
    }
}

async fn list_books(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ListBooksQuery>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);

    let lib_val = q.library_id.as_deref();
    let format_val = q
        .format
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let sort_val = q.sort.as_deref().unwrap_or("title_asc");

    let mut active_filter = q.folder.as_deref().or(q.shelf.as_deref()).map(String::from);
    let mut tag_val = q.tag.clone();

    if let Some(ref af) = active_filter
        && let Some(rest) = af.strip_prefix("tag:")
    {
        tag_val = Some(rest.to_string());
        active_filter = None;
    }

    let mut all_progress = state.db.get_all_progress(&user_slug);
    let fav_ids: HashSet<String> = state
        .db
        .get_favorite_ids(&user_slug)
        .into_iter()
        .collect();
    let tags_map = state.db.get_all_book_tags_map(&user_slug);

    let books: Vec<Book> = if let Some(ref tid) = tag_val {
        let tagged_ids: HashSet<String> = state
            .db
            .get_book_ids_for_tag(&user_slug, tid)
            .into_iter()
            .collect();
        state
            .scanner
            .get_books(None, lib_val, false)
            .into_iter()
            .filter(|b| tagged_ids.contains(&b.id))
            .collect()
    } else if active_filter.as_deref() == Some("favorites") {
        state
            .scanner
            .get_books(None, lib_val, false)
            .into_iter()
            .filter(|b| fav_ids.contains(&b.id))
            .collect()
    } else if active_filter.as_deref() == Some("continue-reading") {
        let in_prog_ids: HashSet<&String> = all_progress
            .iter()
            .filter(|(_, p)| {
                p.status != "not_started"
                    && p.status != "completed"
                    && (p.page > 1
                        || p.cfi.as_deref().map(|s| !s.is_empty()).unwrap_or(false)
                        || p.percent > 0.0)
                    && p.percent < 100.0
            })
            .map(|(id, _)| id)
            .collect();
        state
            .scanner
            .get_books(None, lib_val, false)
            .into_iter()
            .filter(|b| in_prog_ids.contains(&b.id))
            .collect()
    } else if matches!(
        active_filter.as_deref(),
        Some("read" | "read-books" | "completed")
    ) {
        let read_ids: HashSet<&String> = all_progress
            .iter()
            .filter(|(_, p)| p.status == "completed" || p.percent >= 100.0)
            .map(|(id, _)| id)
            .collect();
        state
            .scanner
            .get_books(None, lib_val, false)
            .into_iter()
            .filter(|b| read_ids.contains(&b.id))
            .collect()
    } else {
        state
            .scanner
            .get_books(active_filter.as_deref(), lib_val, false)
    };

    let empty_tags: Vec<Tag> = Vec::new();
    let mut enriched: Vec<(Book, Option<ReadingProgress>, bool, Vec<Tag>)> = books
        .into_iter()
        .map(|b| {
            let mut prog = all_progress.remove(&b.id);
            if let Some(ref mut p) = prog {
                maybe_reconcile_progress(&state, &user_slug, &b, p);
            }
            let is_fav = fav_ids.contains(&b.id);
            let b_tags = tags_map.get(&b.id).unwrap_or(&empty_tags).clone();
            (b, prog, is_fav, b_tags)
        })
        .collect();

    if let Some(ref query_str) = q.query {
        let ql = query_str.trim().to_lowercase();
        if !ql.is_empty() {
            enriched.retain(|(b, _, _, tags)| {
                b.title.to_lowercase().contains(&ql)
                    || b.folder_display.to_lowercase().contains(&ql)
                    || b.shelf_display.to_lowercase().contains(&ql)
                    || tags.iter().any(|t| t.name.to_lowercase().contains(&ql))
            });
        }
    }

    if let Some(ref fmt) = format_val
        && (fmt == "pdf" || fmt == "epub")
    {
        let suffix = format!(".{fmt}");
        enriched.retain(|(b, _, _, _)| b.format == *fmt || b.path.to_lowercase().ends_with(&suffix));
    }

    match sort_val {
        "title_asc" => {
            if matches!(
                active_filter.as_deref(),
                Some("continue-reading" | "read" | "read-books" | "completed")
            ) {
                enriched.sort_by(|a, b| {
                    let ua = a.1.as_ref().and_then(|p| p.updated_at.as_deref()).unwrap_or("");
                    let ub = b.1.as_ref().and_then(|p| p.updated_at.as_deref()).unwrap_or("");
                    ub.cmp(ua)
                });
            } else {
                enriched.sort_by(|a, b| a.0.title.to_lowercase().cmp(&b.0.title.to_lowercase()));
            }
        }
        "title_desc" => {
            enriched.sort_by(|a, b| b.0.title.to_lowercase().cmp(&a.0.title.to_lowercase()));
        }
        "size_desc" => {
            enriched.sort_by(|a, b| b.0.size_bytes.cmp(&a.0.size_bytes));
        }
        "recent" => {
            enriched.sort_by(|a, b| {
                let ua = a.1.as_ref().and_then(|p| p.updated_at.as_deref()).unwrap_or("");
                let ub = b.1.as_ref().and_then(|p| p.updated_at.as_deref()).unwrap_or("");
                ub.cmp(ua)
            });
        }
        _ => {}
    }

    if let Some(ref af) = active_filter
        && !matches!(
            af.as_str(),
            "continue-reading" | "favorites" | "read" | "read-books" | "completed"
        )
    {
        // Rust slice::sort_by is stable, matching Python's Timsort!
        enriched.sort_by_key(|(_, _, is_fav, _)| if *is_fav { 0u8 } else { 1u8 });
    }

    let out_books: Vec<Value> = enriched
        .into_iter()
        .map(|(b, prog, is_fav, tags)| Value::Object(enrich_book(&b, prog, is_fav, &tags)))
        .collect();
    let count = out_books.len();

    Json(json!({
        "books": out_books,
        "count": count
    }))
}

async fn continue_reading(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LibFormatUserQuery>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);

    let format_val = q
        .format
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());

    let recents = state.db.get_recent_progress(&user_slug, 25, false);
    let lib_books: HashMap<String, Book> = state
        .scanner
        .get_books(None, q.library_id.as_deref(), false)
        .into_iter()
        .map(|b| (b.id.clone(), b))
        .collect();
    let fav_ids: HashSet<String> = state.db.get_favorite_ids(&user_slug).into_iter().collect();
    let tags_map = state.db.get_all_book_tags_map(&user_slug);
    let empty_tags: Vec<Tag> = Vec::new();

    let mut results = Vec::new();
    for mut r in recents {
        let Some(ref bid) = r.book_id.clone() else {
            continue;
        };
        let Some(b) = lib_books.get(bid) else {
            continue;
        };
        if let Some(ref fmt) = format_val
            && (fmt == "pdf" || fmt == "epub")
            && b.format != *fmt
            && !b.path.to_lowercase().ends_with(&format!(".{fmt}"))
        {
            continue;
        }
        maybe_reconcile_progress(&state, &user_slug, b, &mut r);
        r.book_id = None;
        let is_fav = fav_ids.contains(&b.id);
        let tags = tags_map.get(&b.id).unwrap_or(&empty_tags);
        results.push(Value::Object(enrich_book(b, Some(r), is_fav, tags)));
        if results.len() >= 10 {
            break;
        }
    }

    Json(json!({ "books": results }))
}

async fn read_books(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LibFormatUserQuery>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);

    let format_val = q
        .format
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());

    let completed = state.db.get_completed_progress(&user_slug, 50);
    let lib_books: HashMap<String, Book> = state
        .scanner
        .get_books(None, q.library_id.as_deref(), false)
        .into_iter()
        .map(|b| (b.id.clone(), b))
        .collect();
    let fav_ids: HashSet<String> = state.db.get_favorite_ids(&user_slug).into_iter().collect();
    let tags_map = state.db.get_all_book_tags_map(&user_slug);
    let empty_tags: Vec<Tag> = Vec::new();

    let mut results = Vec::new();
    for mut r in completed {
        let Some(ref bid) = r.book_id.clone() else {
            continue;
        };
        let Some(b) = lib_books.get(bid) else {
            continue;
        };
        if let Some(ref fmt) = format_val
            && (fmt == "pdf" || fmt == "epub")
            && b.format != *fmt
            && !b.path.to_lowercase().ends_with(&format!(".{fmt}"))
        {
            continue;
        }
        r.book_id = None;
        let is_fav = fav_ids.contains(&b.id);
        let tags = tags_map.get(&b.id).unwrap_or(&empty_tags);
        results.push(Value::Object(enrich_book(b, Some(r), is_fav, tags)));
    }
    let count = results.len();
    Json(json!({ "books": results, "count": count }))
}

async fn save_progress(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<ProgressPayload>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);

    let mut pct = payload.percent;
    if pct.map(|p| p <= 0.0).unwrap_or(true)
        && let Some(ref cfi) = payload.cfi
        && !cfi.is_empty()
        && let Some(b) = state.scanner.find_book(&payload.book_id, None)
        && b.path.to_lowercase().ends_with(".epub")
        && let Some(est) = state.scanner.estimate_epub_percent(&b.path, cfi)
        && est > 0.0
    {
        pct = Some(est);
    }

    let record = state.db.save_progress(
        &user_slug,
        &payload.book_id,
        payload.page,
        payload.total_pages,
        payload.zoom,
        payload.invert_colors,
        payload.cfi.as_deref(),
        pct,
    );
    Json(json!({ "status": "ok", "progress": record }))
}

async fn save_zoom(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<ZoomPayload>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    let record = state.db.set_zoom(&user_slug, &payload.book_id, payload.zoom);
    Json(json!({ "status": "ok", "record": record }))
}

async fn save_night_mode(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<NightModePayload>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    let record = state
        .db
        .set_night_mode(&user_slug, &payload.book_id, payload.invert_colors);
    Json(json!({ "status": "ok", "record": record }))
}

async fn update_book_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<StatusPayload>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    let b = state
        .scanner
        .find_book(&payload.book_id, None)
        .ok_or_else(|| ApiError::not_found("Book not found"))?;

    match payload.status.as_str() {
        "not_started" => {
            let rec = state.db.reset_progress(&user_slug, &payload.book_id);
            Ok(Json(json!({ "status": "ok", "progress": rec })))
        }
        "completed" => {
            let is_epub = b.format == "epub" || b.path.to_lowercase().ends_with(".epub");
            let total_pages = if is_epub {
                100
            } else {
                let p = PathBuf::from(&b.path);
                tokio::task::spawn_blocking(move || pdf::get_pdf_info(&p).map(|i| i.total_pages))
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or(1)
            };
            let rec = state
                .db
                .mark_completed(&user_slug, &payload.book_id, total_pages);
            Ok(Json(json!({ "status": "ok", "progress": rec })))
        }
        _ => Err(ApiError::bad_request(
            "Invalid status. Must be 'not_started' or 'completed'",
        )),
    }
}

async fn get_books_libraries_map(State(state): State<AppState>) -> Json<Value> {
    Json(json!({ "map": state.db.get_books_libraries_map() }))
}

async fn get_book(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    Query(q): Query<UserOnlyQuery>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);

    let b = state
        .scanner
        .find_book(&book_id, None)
        .ok_or_else(|| ApiError::not_found("Book not found"))?;

    let mut prog = state.db.get_progress(&user_slug, &book_id);
    if let Some(ref mut p) = prog {
        maybe_reconcile_progress(&state, &user_slug, &b, p);
        p.book_id = None;
    }

    let is_fav = state.db.is_favorite(&user_slug, &book_id);
    let tags = state.db.get_book_tags(&user_slug, &book_id);
    let annotations = state.db.get_annotations(&user_slug, &book_id);

    let mut obj = enrich_book(&b, prog, is_fav, &tags);
    obj.insert("annotations_count".into(), json!(annotations.len()));
    obj.insert("annotations".into(), serde_json::to_value(annotations).unwrap_or_else(|_| json!([])));

    if b.format == "pdf" && !b.path.is_empty() && FsPath::new(&b.path).is_file() {
        let p = PathBuf::from(&b.path);
        if let Ok(Some(info)) = tokio::task::spawn_blocking(move || pdf::get_pdf_info(&p)).await {
            obj.insert("total_pages".into(), json!(info.total_pages));
            if let Some(Value::Object(prog_map)) = obj.get_mut("progress") {
                let cur_tp = prog_map
                    .get("total_pages")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                if cur_tp <= 1 {
                    prog_map.insert("total_pages".into(), json!(info.total_pages));
                }
            }
            if let Some(auth) = info.author
                && b.author.is_empty()
            {
                obj.insert("author".into(), json!(auth));
            }
            if let Some(subj) = info.subject
                && b.description.is_empty()
            {
                obj.insert("description".into(), json!(subj));
            }
            if let Some(creator) = info.creator {
                obj.insert("creator".into(), json!(creator));
            }
            if let Some(cdate) = info.creation_date {
                obj.insert("creation_date".into(), json!(cdate));
            }
        }
    }

    Ok(Json(Value::Object(obj)))
}

async fn get_cover(
    State(state): State<AppState>,
    Path(book_id): Path<String>,
    Query(q): Query<CoverQuery>,
    req: Request,
) -> Result<Response, ApiError> {
    let b = state
        .scanner
        .find_book(&book_id, None)
        .ok_or_else(|| ApiError::not_found("Book not found"))?;

    let fmt = q.format.as_deref().unwrap_or("").trim().to_lowercase();
    let cover_mgr = state.cover_mgr.clone();
    let b_path = b.path.clone();
    let b_title = b.title.clone();
    let bid = book_id.clone();

    let (cover_path, media_type) = if fmt == "jpg" || fmt == "jpeg" {
        let path = tokio::task::spawn_blocking(move || {
            cover_mgr.get_jpeg_cover_path(&bid, Some(&b_path), &b_title)
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
        (path, "image/jpeg")
    } else {
        let path = tokio::task::spawn_blocking(move || {
            cover_mgr.generate_cover(&b_path, &bid, &b_title)
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
        (path, "image/webp")
    };

    let mut resp = match ServeFile::new(&cover_path).oneshot(req).await {
        Ok(r) => r.into_response(),
        Err(never) => match never {},
    };
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(media_type));
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    Ok(resp)
}

async fn stream_book_file(
    State(state): State<AppState>,
    Path(book_id): Path<String>,
    req: Request,
) -> Result<Response, ApiError> {
    let clean_id = book_id
        .strip_suffix(".epub")
        .or_else(|| book_id.strip_suffix(".pdf"))
        .unwrap_or(&book_id);

    let b = state
        .scanner
        .find_book(clean_id, None)
        .or_else(|| state.scanner.find_book(&book_id, None))
        .ok_or_else(|| ApiError::not_found("Book file not found"))?;

    if !FsPath::new(&b.path).exists() {
        return Err(ApiError::not_found("Book file not found"));
    }

    let is_epub = b.format == "epub" || b.path.to_lowercase().ends_with(".epub");
    let media_type = if is_epub {
        "application/epub+zip"
    } else {
        "application/pdf"
    };

    let mut resp = match ServeFile::new(&b.path).oneshot(req).await {
        Ok(r) => r.into_response(),
        Err(never) => match never {},
    };

    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(media_type));

    let safe_fname = b.filename.replace(['"', '\\', '\r', '\n'], "_");
    if let Ok(val) = HeaderValue::from_str(&format!("inline; filename=\"{safe_fname}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, val);
    }

    Ok(resp)
}

async fn get_favorites(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LibFormatUserQuery>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    let format_val = q
        .format
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());

    let fav_ids: HashSet<String> = state.db.get_favorite_ids(&user_slug).into_iter().collect();
    let mut all_progress = state.db.get_all_progress(&user_slug);
    let tags_map = state.db.get_all_book_tags_map(&user_slug);
    let empty_tags: Vec<Tag> = Vec::new();

    let lib_books = state.scanner.get_books(None, q.library_id.as_deref(), false);
    let mut books = Vec::new();
    let mut favorite_ids = Vec::new();

    for b in lib_books {
        if !fav_ids.contains(&b.id) {
            continue;
        }
        if let Some(ref fmt) = format_val
            && (fmt == "pdf" || fmt == "epub")
            && b.format != *fmt
            && !b.path.to_lowercase().ends_with(&format!(".{fmt}"))
        {
            continue;
        }
        let prog = all_progress.remove(&b.id);
        let tags = tags_map.get(&b.id).unwrap_or(&empty_tags);
        favorite_ids.push(b.id.clone());
        books.push(Value::Object(enrich_book(&b, prog, true, tags)));
    }
    let count = books.len();
    Json(json!({
        "favorite_ids": favorite_ids,
        "books": books,
        "count": count
    }))
}

async fn toggle_favorite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<ToggleFavoritePayload>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&raw_user);
    let is_fav = state.db.toggle_favorite(&user_slug, &payload.book_id);
    let favorite_ids = state.db.get_favorite_ids(&user_slug);
    Json(json!({
        "status": "ok",
        "book_id": payload.book_id,
        "is_favorite": is_fav,
        "favorite_ids": favorite_ids,
    }))
}

async fn upload_book(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    let mut folder_id: Option<String> = None;
    let mut library_id: Option<String> = None;
    let mut filename: Option<String> = None;
    let mut temp_file_path: Option<PathBuf> = None;

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Invalid multipart payload: {e}")))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "folder_id" => {
                folder_id = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| ApiError::bad_request(e.to_string()))?,
                );
            }
            "library_id" => {
                let txt = field
                    .text()
                    .await
                    .map_err(|e| ApiError::bad_request(e.to_string()))?;
                if !txt.trim().is_empty() {
                    library_id = Some(txt);
                }
            }
            "file" => {
                let raw_name = field.file_name().unwrap_or("").trim().to_string();
                let base_name = FsPath::new(&raw_name)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                if base_name.is_empty() {
                    return Err(ApiError::bad_request("Filename cannot be empty"));
                }
                let lower = base_name.to_lowercase();
                if !lower.ends_with(".pdf") && !lower.ends_with(".epub") {
                    return Err(ApiError::bad_request(
                        "Only PDF and EPUB files are supported.",
                    ));
                }
                filename = Some(base_name.clone());

                let tmp_path = std::env::temp_dir()
                    .join(format!("uzilib_upload_{}.tmp", uuid::Uuid::new_v4().simple()));
                let mut f = tokio::fs::File::create(&tmp_path)
                    .await
                    .map_err(|e| ApiError::internal(format!("Failed creating temp file: {e}")))?;

                let mut first_bytes = Vec::new();
                let mut total_bytes = 0usize;
                while let Some(chunk) = field
                    .chunk()
                    .await
                    .map_err(|e| ApiError::bad_request(format!("Upload read error: {e}")))?
                {
                    if first_bytes.len() < 1024 {
                        let need = 1024 - first_bytes.len();
                        first_bytes.extend_from_slice(&chunk[..chunk.len().min(need)]);
                    }
                    total_bytes += chunk.len();
                    if let Err(e) = f.write_all(&chunk).await {
                        let _ = tokio::fs::remove_file(&tmp_path).await;
                        return Err(ApiError::internal(format!("Failed writing upload: {e}")));
                    }
                }
                let _ = f.flush().await;
                drop(f);

                if total_bytes == 0 {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return Err(ApiError::bad_request("Uploaded file is empty."));
                }
                if lower.ends_with(".pdf") && !first_bytes.windows(4).any(|w| w == b"%PDF") {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return Err(ApiError::bad_request(
                        "The file is not a valid PDF document.",
                    ));
                }
                if lower.ends_with(".epub") && !first_bytes.starts_with(b"PK") {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return Err(ApiError::bad_request(
                        "The file is not a valid EPUB document.",
                    ));
                }
                temp_file_path = Some(tmp_path);
            }
            _ => {}
        }
    }

    let tmp_path = temp_file_path.ok_or_else(|| ApiError::bad_request("Missing file field"))?;
    let fname = filename.ok_or_else(|| ApiError::bad_request("Filename cannot be empty"))?;
    let folder = match folder_id {
        Some(f) if !f.trim().is_empty() => f,
        _ => {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(ApiError::bad_request("Missing folder_id"));
        }
    };

    let (lib_id, lib_path) = state.scanner.resolve_library(library_id.as_deref());
    if lib_path.is_empty() || !FsPath::new(&lib_path).is_dir() {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(ApiError::not_found("Library path not found."));
    }

    let clean_folder = FsPath::new(folder.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    let target_dir = if folder == "_general" {
        PathBuf::from(&lib_path)
    } else {
        PathBuf::from(&lib_path).join(&clean_folder)
    };

    if !target_dir.is_dir() {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(ApiError::not_found(format!(
            "Folder '{folder}' does not exist on disk."
        )));
    }

    let dest_path = target_dir.join(&fname);
    if dest_path.exists() {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(ApiError::conflict(format!(
            "A book named '{fname}' already exists in this folder."
        )));
    }

    // Move or copy across filesystems
    if tokio::fs::rename(&tmp_path, &dest_path).await.is_err() {
        if let Err(e) = tokio::fs::copy(&tmp_path, &dest_path).await {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            let _ = tokio::fs::remove_file(&dest_path).await;
            return Err(ApiError::internal(format!(
                "Failed to save book to disk: {e}"
            )));
        }
        let _ = tokio::fs::remove_file(&tmp_path).await;
    }

    state.scanner.rescan_library(Some(&lib_id));
    let actual_shelf = if folder == "_general" {
        "_general"
    } else {
        clean_folder.as_str()
    };
    let book_id = compute_book_id(actual_shelf, &fname, &lib_id);
    let created_book = state.scanner.find_book(&book_id, Some(&lib_id));

    Ok(Json(json!({
        "status": "ok",
        "message": format!("Book '{fname}' uploaded successfully."),
        "book": created_book,
        "book_id": book_id,
        "folder_id": folder,
    })))
}
