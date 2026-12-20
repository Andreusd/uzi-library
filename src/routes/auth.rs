//! PIN authentication routes and middleware for UziLibrary.

use crate::auth::{PairResult, SESSION_COOKIE};
use crate::state::{AppState, parse_cookies};
use crate::tls::local_hostname;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use serde::Deserialize;
use serde_json::json;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/auth/info", get(api_auth_info))
        .route("/api/auth/check", get(api_auth_check))
        .route("/api/auth/pair", post(api_pair))
        .route("/api/pair", post(api_pair))
        .route("/api/auth/logout", post(api_logout))
        .route("/legacy/pair", post(legacy_pair))
}

pub fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    if let Some(tok) = headers
        .get_all(header::AUTHORIZATION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| v.trim().strip_prefix("Bearer ").map(|t| t.trim().to_string()))
        .next_back()
        && !tok.is_empty()
    {
        return Some(tok);
    }

    let cookies = parse_cookies(headers);
    cookies
        .get(SESSION_COOKIE)
        .filter(|v| !v.is_empty())
        .cloned()
}

pub fn is_request_authenticated(state: &AppState, headers: &HeaderMap) -> bool {
    if !state.require_pin {
        return true;
    }
    extract_session_token(headers)
        .as_deref()
        .is_some_and(|tok| state.auth.verify_token(tok))
}

fn build_session_cookie(token: &str, tls_enabled: bool, max_age: u64) -> String {
    let secure = if tls_enabled { "; Secure" } else { "" };
    format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
    )
}

fn is_public_api_path(path: &str) -> bool {
    matches!(
        path,
        "/api/auth/info" | "/api/auth/pair" | "/api/pair" | "/api/auth/logout"
    )
}

pub async fn require_auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if !state.require_pin {
        return next.run(req).await;
    }

    let path = req.uri().path();
    if path.starts_with("/api/")
        && !is_public_api_path(path)
        && !is_request_authenticated(&state, req.headers())
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "detail": "Unauthorized", "error": "Unauthorized" })),
        )
            .into_response();
    }

    next.run(req).await
}

async fn api_auth_info(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let authenticated = is_request_authenticated(&state, &headers);
    Json(json!({
        "ok": true,
        "name": "UziLibrary",
        "version": env!("CARGO_PKG_VERSION"),
        "hostname": local_hostname(),
        "require_pin": state.require_pin,
        "tls": state.tls_enabled,
        "authenticated": authenticated,
    }))
    .into_response()
}

async fn api_auth_check(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !is_request_authenticated(&state, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "detail": "Unauthorized", "error": "Unauthorized" })),
        )
            .into_response();
    }
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct PairPayload {
    pin: String,
}

async fn api_pair(State(state): State<AppState>, Json(payload): Json<PairPayload>) -> Response {
    match state.auth.pair_with_pin(&payload.pin) {
        PairResult::Ok(token) => {
            let cookie = build_session_cookie(&token, state.tls_enabled, 2_592_000);
            let mut resp = Json(json!({
                "ok": true,
                "token": token,
            }))
            .into_response();
            if let Ok(val) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().insert(header::SET_COOKIE, val);
            }
            resp
        }
        PairResult::InvalidPin => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "PIN inválido", "detail": "Invalid PIN" })),
        )
            .into_response(),
        PairResult::LockedOut { retry_after_secs } => (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "ok": false,
                "error": format!("Muitas tentativas. Tente novamente em {retry_after_secs}s."),
                "retry_after_secs": retry_after_secs,
            })),
        )
            .into_response(),
    }
}

async fn api_logout(State(state): State<AppState>) -> Response {
    let cookie = build_session_cookie("", state.tls_enabled, 0);
    let mut resp = Json(json!({ "ok": true })).into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    resp
}

#[derive(Deserialize)]
struct LegacyPairForm {
    pin: String,
}

async fn legacy_pair(
    State(state): State<AppState>,
    Form(form): Form<LegacyPairForm>,
) -> Response {
    match state.auth.pair_with_pin(&form.pin) {
        PairResult::Ok(token) => {
            let cookie = build_session_cookie(&token, state.tls_enabled, 2_592_000);
            let mut resp = Redirect::to("/legacy").into_response();
            if let Ok(val) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().insert(header::SET_COOKIE, val);
            }
            resp
        }
        PairResult::InvalidPin => Redirect::to("/legacy?pin_err=1").into_response(),
        PairResult::LockedOut { .. } => Redirect::to("/legacy?pin_err=locked").into_response(),
    }
}

pub fn render_legacy_pin_page(error_code: Option<&str>) -> String {
    let err_html = match error_code {
        Some("1") => r#"<p style="color:#f87171;font-size:14px;">PIN inválido. Tente novamente.</p>"#,
        Some("locked") => r#"<p style="color:#fbbf24;font-size:14px;">Muitas tentativas. Aguarde 30s.</p>"#,
        _ => "",
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="pt-BR">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Uzi Library — PIN</title>
</head>
<body style="background:#111;color:#eee;font-family:-apple-system,Helvetica,Arial,sans-serif;text-align:center;padding:40px 20px;">
  <div style="max-width:340px;margin:0 auto;background:#1c1c1e;border:1px solid #333;border-radius:14px;padding:28px 22px;">
    <h2 style="margin:0 0 8px 0;">📖 Uzi Library</h2>
    <p style="color:#aaa;font-size:14px;margin:0 0 18px 0;">Digite o PIN de 6 dígitos</p>
    {err_html}
    <form method="POST" action="/legacy/pair">
      <input type="password" name="pin" pattern="[0-9]*" inputmode="numeric" maxlength="6" autofocus required
             style="width:180px;font-size:26px;letter-spacing:8px;text-align:center;padding:10px;border-radius:8px;border:1px solid #444;background:#111;color:#fff;" />
      <br /><br />
      <button type="submit" style="background:#3b8eff;color:#fff;border:none;border-radius:8px;padding:10px 28px;font-size:16px;font-weight:bold;">Entrar</button>
    </form>
  </div>
</body>
</html>"#
    )
}
