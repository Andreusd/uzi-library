use crate::ai::tts::{TtsError, ai_voices, synthesize_speech};
use crate::db::normalize_username;
use crate::models::{
    AiChatPayload, AiSettingsPayload, AiTtsPayload, CreateAiConversationPayload,
    UpdateAiConversationPayload,
};
use crate::state::{ApiError, AppState, extract_request_user};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::convert::Infallible;
use tokio::sync::mpsc;
use tokio_stream::wrappers::UnboundedReceiverStream;

#[derive(Deserialize)]
pub struct ConversationsQuery {
    pub book_id: String,
    pub user: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct UserOnlyQuery {
    pub user: Option<String>,
}

#[derive(Deserialize)]
pub struct TtsGetQuery {
    pub text: String,
    pub voice: Option<String>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/ai/status", get(get_ai_status))
        .route(
            "/api/ai/settings",
            get(get_ai_settings).post(update_ai_settings),
        )
        .route(
            "/api/ai/conversations",
            get(list_conversations).post(create_conversation),
        )
        .route(
            "/api/ai/conversations/{conversation_id}/messages",
            get(get_conversation_messages),
        )
        .route(
            "/api/ai/conversations/{conversation_id}",
            patch(update_conversation).delete(delete_conversation),
        )
        .route("/api/ai/chat", post(chat_stream))
        .route("/api/ai/message", post(chat_message))
        .route("/api/ai/tts/voices", get(get_ai_tts_voices))
        .route("/api/ai/tts", get(get_ai_tts).post(post_ai_tts))
}

pub fn generate_ai_title(prompt: &str, location: Option<&str>) -> String {
    let mut cleaned = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        cleaned = "Nova conversa".to_string();
    }

    let mut loc_prefix = String::new();
    if let Some(loc) = location {
        let trimmed = loc.trim();
        let lower = trimmed.to_lowercase();
        let has_ext = [".xhtml", ".html", ".htm", ".xml"]
            .iter()
            .any(|e| lower.contains(e));
        if !trimmed.is_empty() && trimmed.chars().count() <= 25 && !has_ext {
            loc_prefix = format!("{trimmed}: ");
        }
    }

    let max_len = 50usize.saturating_sub(loc_prefix.chars().count());
    if cleaned.chars().count() > max_len {
        let truncated: String = cleaned.chars().take(max_len).collect();
        let base = truncated
            .rsplit_once(' ')
            .map(|(a, _)| a)
            .unwrap_or(&truncated);
        cleaned = format!("{base}...");
    }

    format!("{loc_prefix}{cleaned}")
}

fn mask_key(key: &str) -> String {
    if key.is_empty() {
        String::new()
    } else if key.len() > 4 {
        format!("...{}", &key[key.len() - 4..])
    } else {
        "***".to_string()
    }
}

async fn get_ai_status(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "available": state.ai_mgr.is_available(),
        "engine": state.ai_mgr.engine_name(),
    }))
}

async fn get_ai_settings(State(state): State<AppState>) -> Json<Value> {
    let stored_key = state.ai_mgr.provider.api_key();
    let stored_model = state.ai_mgr.provider.model();
    Json(json!({
        "has_api_key": !stored_key.is_empty(),
        "api_key_masked": mask_key(&stored_key),
        "model": stored_model,
        "available": state.ai_mgr.is_available(),
    }))
}

async fn update_ai_settings(
    State(state): State<AppState>,
    Json(payload): Json<AiSettingsPayload>,
) -> Json<Value> {
    if let Some(ref k) = payload.api_key {
        state.db.set_setting_str("gemini_api_key", k.trim());
    }
    if let Some(ref m) = payload.model
        && !m.trim().is_empty()
    {
        state.db.set_setting_str("gemini_model", m.trim());
    }
    let stored_key = state.ai_mgr.provider.api_key();
    let stored_model = state.ai_mgr.provider.model();
    Json(json!({
        "status": "ok",
        "has_api_key": !stored_key.is_empty(),
        "api_key_masked": mask_key(&stored_key),
        "model": stored_model,
        "available": state.ai_mgr.is_available(),
    }))
}

async fn list_conversations(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ConversationsQuery>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let (user_slug, _) = normalize_username(Some(&raw_user));
    let convs = state.db.list_ai_conversations(&user_slug, &q.book_id);
    Json(json!({ "conversations": convs }))
}

async fn get_conversation_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<String>,
    Query(q): Query<UserOnlyQuery>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let (user_slug, _) = normalize_username(Some(&raw_user));
    let conv = state
        .db
        .get_ai_conversation(&user_slug, &conversation_id)
        .ok_or_else(|| ApiError::not_found("Conversation not found"))?;
    let messages = state.db.get_ai_messages(&conversation_id);
    Ok(Json(json!({
        "conversation": conv,
        "messages": messages,
    })))
}

async fn create_conversation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<CreateAiConversationPayload>,
) -> Json<Value> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let (user_slug, _) = normalize_username(Some(&raw_user));
    let title = payload
        .title
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| generate_ai_title("Nova conversa", payload.location.as_deref()));
    let conv = state
        .db
        .create_ai_conversation(&user_slug, &payload.book_id, &title, None);
    Json(json!({ "conversation": conv }))
}

async fn update_conversation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<String>,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<UpdateAiConversationPayload>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let (user_slug, _) = normalize_username(Some(&raw_user));
    let clean_title = payload.title.trim();
    if clean_title.is_empty() {
        return Err(ApiError::bad_request("Title cannot be empty"));
    }
    let conv = state
        .db
        .update_ai_conversation(&user_slug, &conversation_id, clean_title)
        .ok_or_else(|| ApiError::not_found("Conversation not found"))?;
    Ok(Json(json!({ "conversation": conv })))
}

async fn delete_conversation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<String>,
    Query(q): Query<UserOnlyQuery>,
) -> Result<Json<Value>, ApiError> {
    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let (user_slug, _) = normalize_username(Some(&raw_user));
    if !state.db.delete_ai_conversation(&user_slug, &conversation_id) {
        return Err(ApiError::not_found("Conversation not found"));
    }
    Ok(Json(json!({ "status": "deleted", "id": conversation_id })))
}

async fn chat_stream(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<AiChatPayload>,
) -> Result<Response, ApiError> {
    if payload.messages.is_empty() {
        return Err(ApiError::bad_request("Messages list cannot be empty"));
    }

    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let (user_slug, _) = normalize_username(Some(&raw_user));
    let book_id_for_db = payload.book_id.as_deref().unwrap_or("default");

    let active_conv = payload
        .conversation_id
        .as_deref()
        .and_then(|cid| state.db.get_ai_conversation(&user_slug, cid))
        .unwrap_or_else(|| {
            let last_prompt = payload
                .messages
                .last()
                .map(|m| m.content.as_str())
                .unwrap_or("");
            let title = generate_ai_title(last_prompt, payload.location.as_deref());
            state.db.create_ai_conversation(
                &user_slug,
                book_id_for_db,
                &title,
                payload.conversation_id.as_deref(),
            )
        });
    let active_conv_id = active_conv.id.clone();
    let active_title = active_conv.title.clone();

    if let Some(last) = payload.messages.last()
        && last.role == "user"
    {
        state.db.add_ai_message(
            &active_conv_id,
            "user",
            &last.content,
            payload.location.as_deref(),
        );
    }

    let (sse_tx, sse_rx) = mpsc::unbounded_channel::<Result<String, Infallible>>();

    let state_clone = state.clone();
    let conv_id_clone = active_conv_id.clone();
    tokio::spawn(async move {
        let init_event = json!({
            "conversation_id": conv_id_clone,
            "title": active_title
        });
        let _ = sse_tx.send(Ok(format!("data: {init_event}\n\n")));

        let (chunk_tx, mut chunk_rx) = mpsc::unbounded_channel::<String>();
        let ai_mgr = state_clone.ai_mgr.clone();
        let messages = payload.messages;
        let contexts = payload.contexts.unwrap_or_default();
        let book_id = payload.book_id;
        let book_title = payload.book_title;
        let book_author = payload.book_author;
        let location = payload.location;
        let page = payload.page;
        let system_prompt = payload.system_prompt;
        let cid_for_ai = conv_id_clone.clone();

        let loc_for_save = location.clone();
        let producer = tokio::spawn(async move {
            ai_mgr
                .stream_chat(
                    &messages,
                    Some(&cid_for_ai),
                    book_id.as_deref(),
                    book_title.as_deref(),
                    book_author.as_deref(),
                    location.as_deref(),
                    page,
                    &contexts,
                    system_prompt.as_deref(),
                    chunk_tx,
                )
                .await;
        });

        let mut accumulated = String::new();
        while let Some(chunk) = chunk_rx.recv().await {
            if !chunk.is_empty() {
                accumulated.push_str(&chunk);
                let data = json!({ "chunk": chunk });
                if sse_tx.send(Ok(format!("data: {data}\n\n"))).is_err() {
                    break;
                }
            }
        }
        let _ = producer.await;

        let trimmed = accumulated.trim();
        if !trimmed.is_empty() {
            state_clone.db.add_ai_message(
                &conv_id_clone,
                "assistant",
                trimmed,
                loc_for_save.as_deref(),
            );
        }

        let _ = sse_tx.send(Ok(format!("data: {}\n\n", json!({ "done": true }))));
    });

    let body = Body::from_stream(UnboundedReceiverStream::new(sse_rx));
    let mut resp = Response::new(body);
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    resp.headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
    resp.headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(resp)
}

async fn chat_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UserOnlyQuery>,
    Json(payload): Json<AiChatPayload>,
) -> Result<Json<Value>, ApiError> {
    if payload.messages.is_empty() {
        return Err(ApiError::bad_request("Messages list cannot be empty"));
    }

    let raw_user = extract_request_user(&headers, q.user.as_deref());
    let (user_slug, _) = normalize_username(Some(&raw_user));
    let book_id_for_db = payload.book_id.as_deref().unwrap_or("default");

    let active_conv = payload
        .conversation_id
        .as_deref()
        .and_then(|cid| state.db.get_ai_conversation(&user_slug, cid))
        .unwrap_or_else(|| {
            let last_prompt = payload
                .messages
                .last()
                .map(|m| m.content.as_str())
                .unwrap_or("");
            let title = generate_ai_title(last_prompt, payload.location.as_deref());
            state.db.create_ai_conversation(
                &user_slug,
                book_id_for_db,
                &title,
                payload.conversation_id.as_deref(),
            )
        });
    let active_conv_id = active_conv.id.clone();

    if let Some(last) = payload.messages.last()
        && last.role == "user"
    {
        state.db.add_ai_message(
            &active_conv_id,
            "user",
            &last.content,
            payload.location.as_deref(),
        );
    }

    let contexts = payload.contexts.unwrap_or_default();
    let reply = state
        .ai_mgr
        .generate_chat(
            &payload.messages,
            Some(&active_conv_id),
            payload.book_id.as_deref(),
            payload.book_title.as_deref(),
            payload.book_author.as_deref(),
            payload.location.as_deref(),
            payload.page,
            &contexts,
            payload.system_prompt.as_deref(),
        )
        .await;

    let trimmed = reply.trim();
    if !trimmed.is_empty() {
        state.db.add_ai_message(
            &active_conv_id,
            "assistant",
            trimmed,
            payload.location.as_deref(),
        );
    }

    Ok(Json(json!({
        "reply": reply,
        "conversation_id": active_conv_id,
        "title": active_conv.title,
        "status": "ok",
    })))
}

async fn get_ai_tts_voices(State(state): State<AppState>) -> Json<Value> {
    let key = state.ai_mgr.provider.api_key();
    Json(json!({
        "available": !key.is_empty(),
        "voices": ai_voices(),
    }))
}

fn tts_response(wav_bytes: Vec<u8>) -> Response {
    let mut resp = (StatusCode::OK, wav_bytes).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("audio/wav"),
    );
    resp.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline; filename=speech.wav"),
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=604800, immutable"),
    );
    resp
}

async fn post_ai_tts(
    State(state): State<AppState>,
    Json(payload): Json<AiTtsPayload>,
) -> Result<Response, ApiError> {
    if payload.text.trim().is_empty() {
        return Err(ApiError::bad_request("Text cannot be empty"));
    }
    let voice = payload.voice.as_deref().unwrap_or("Aoede");
    match synthesize_speech(
        &state.db,
        &state.http_client,
        &state.tts_cache_dir,
        &payload.text,
        voice,
        None,
    )
    .await
    {
        Ok(bytes) => Ok(tts_response(bytes)),
        Err(TtsError::BadRequest(msg)) => Err(ApiError::bad_request(msg)),
        Err(TtsError::Internal(msg)) => Err(ApiError::internal(msg)),
    }
}

async fn get_ai_tts(
    State(state): State<AppState>,
    Query(q): Query<TtsGetQuery>,
) -> Result<Response, ApiError> {
    if q.text.trim().is_empty() {
        return Err(ApiError::bad_request("Text cannot be empty"));
    }
    let voice = q.voice.as_deref().unwrap_or("Aoede");
    match synthesize_speech(
        &state.db,
        &state.http_client,
        &state.tts_cache_dir,
        &q.text,
        voice,
        None,
    )
    .await
    {
        Ok(bytes) => Ok(tts_response(bytes)),
        Err(TtsError::BadRequest(msg)) => Err(ApiError::bad_request(msg)),
        Err(TtsError::Internal(msg)) => Err(ApiError::internal(msg)),
    }
}
