pub mod activity;
pub mod ai;
pub mod auth;
pub mod books;
pub mod legacy;
pub mod libraries;
pub mod lookup;
pub mod tags;
pub mod users;

use crate::state::{ApiError, AppState};
use axum::Router;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use std::path::PathBuf;
use tower::ServiceExt;
use tower_http::cors::CorsLayer;
use tower_http::services::ServeFile;

async fn track_activity_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    state.record_activity();
    next.run(req).await
}

async fn serve_root(State(state): State<AppState>, headers: HeaderMap, req: Request) -> Response {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if ua.contains("OS 9_") || ua.contains("OS 8_") || ua.contains("OS 7_") {
        return Redirect::temporary("/legacy").into_response();
    }

    let index_path = state.client_dist.join("index.html");
    if !index_path.is_file() {
        return (StatusCode::NOT_FOUND, "Client build not found").into_response();
    }

    match ServeFile::new(&index_path).oneshot(req).await {
        Ok(resp) => {
            let mut r = resp.into_response();
            r.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-cache, must-revalidate"),
            );
            r
        }
        Err(never) => match never {},
    }
}

async fn serve_spa(
    State(state): State<AppState>,
    Path(full_path): Path<String>,
    req: Request,
) -> Response {
    if full_path.starts_with("api/") || full_path == "api" {
        return ApiError::not_found("Endpoint not found").into_response();
    }

    if !state.client_dist.is_dir() {
        return ApiError::not_found("Endpoint not found").into_response();
    }

    // Prevent directory traversal outside client_dist
    let rel = PathBuf::from(&full_path);
    let candidate = state.client_dist.join(&rel);
    let safe_file = if let (Ok(base), Ok(canon)) = (
        state.client_dist.canonicalize(),
        candidate.canonicalize(),
    ) && canon.starts_with(&base)
        && canon.is_file()
    {
        Some(canon)
    } else {
        None
    };

    if let Some(file_path) = safe_file {
        let cache_val = if full_path == "sw.js" || full_path == "index.html" {
            Some("no-cache, must-revalidate")
        } else if full_path.starts_with("assets/") {
            Some("public, max-age=31536000, immutable")
        } else if matches!(
            full_path.as_str(),
            "manifest.json" | "favicon.svg" | "icons.svg"
        ) {
            Some("public, max-age=86400")
        } else {
            None
        };

        return match ServeFile::new(&file_path).oneshot(req).await {
            Ok(resp) => {
                let mut r = resp.into_response();
                if let Some(cv) = cache_val {
                    r.headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cv));
                }
                r
            }
            Err(never) => match never {},
        };
    }

    let index_path = state.client_dist.join("index.html");
    if index_path.is_file() {
        match ServeFile::new(&index_path).oneshot(req).await {
            Ok(resp) => {
                let mut r = resp.into_response();
                r.headers_mut().insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("no-cache, must-revalidate"),
                );
                r
            }
            Err(never) => match never {},
        }
    } else {
        ApiError::not_found("Not found").into_response()
    }
}

pub fn build_router(state: AppState) -> Router {
    let mut app = Router::new()
        .merge(auth::router())
        .merge(users::router())
        .merge(libraries::router())
        .merge(books::router())
        .merge(tags::router())
        .merge(lookup::router())
        .merge(ai::router())
        .merge(activity::router())
        .merge(legacy::router())
        .route("/", get(serve_root))
        .route("/{*full_path}", get(serve_spa));

    app = app
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth_middleware,
        ))
        .layer(DefaultBodyLimit::max(512 * 1024 * 1024))
        .layer(CorsLayer::very_permissive())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            track_activity_middleware,
        ));

    app.with_state(state)
}
