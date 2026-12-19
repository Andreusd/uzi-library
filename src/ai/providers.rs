use crate::ai::context::BookContextExtractor;
use crate::db::Database;
use crate::models::AiChatMessageInput;
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

pub fn search_book_tool_decl() -> Value {
    json!({
        "functionDeclarations": [
            {
                "name": "search_book",
                "description": "Searches earlier chapters or pages of the active book up to the reader's current location for previous mentions of a character, term, event, or phrase. Returns matching chapter names, pages, and context snippets.",
                "parameters": {
                    "type": "OBJECT",
                    "properties": {
                        "query": {
                            "type": "STRING",
                            "description": "The exact character name, term, keyword, or phrase to search for."
                        }
                    },
                    "required": ["query"]
                }
            }
        ]
    })
}

#[derive(Clone)]
pub struct ToolContext {
    pub extractor: Arc<BookContextExtractor>,
    pub book_id: String,
    pub location: Option<String>,
    pub page: Option<i64>,
}

impl ToolContext {
    pub async fn execute(&self, name: &str, args: &Value) -> Value {
        if name == "search_book" {
            let query = args
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if query.is_empty() {
                return json!({
                    "results": [],
                    "count": 0,
                    "message": "Search query was empty."
                });
            }
            let extractor = self.extractor.clone();
            let book_id = self.book_id.clone();
            let location = self.location.clone();
            let page = self.page;
            let matches = tokio::task::spawn_blocking(move || {
                extractor.search_book_text(&book_id, &query, location.as_deref(), page, 5)
            })
            .await
            .unwrap_or_default();
            let count = matches.len();
            json!({ "results": matches, "count": count })
        } else {
            json!({ "error": format!("Unknown tool: {name}") })
        }
    }
}

pub enum ProviderKind {
    Gemini,
    Dummy,
}

pub struct AiProvider {
    pub kind: ProviderKind,
    pub db: Arc<Database>,
    pub client: reqwest::Client,
}

impl AiProvider {
    pub fn new(db: Arc<Database>, client: reqwest::Client) -> Self {
        let pref = std::env::var("UZI_AI_PROVIDER")
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let kind = if pref == "dummy" {
            ProviderKind::Dummy
        } else {
            ProviderKind::Gemini
        };
        Self { kind, db, client }
    }

    pub fn engine_name(&self) -> &'static str {
        match self.kind {
            ProviderKind::Gemini => "gemini_flash",
            ProviderKind::Dummy => "dummy",
        }
    }

    pub fn api_key(&self) -> String {
        if let Some(stored) = self.db.get_setting_str("gemini_api_key")
            && !stored.trim().is_empty()
        {
            return stored.trim().to_string();
        }
        std::env::var("GEMINI_API_KEY")
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    pub fn model(&self) -> String {
        if let Some(stored) = self.db.get_setting_str("gemini_model")
            && !stored.trim().is_empty()
        {
            return stored.trim().to_string();
        }
        let env_m = std::env::var("GEMINI_MODEL").unwrap_or_default();
        if !env_m.trim().is_empty() {
            env_m.trim().to_string()
        } else {
            "gemini-3.5-flash".to_string()
        }
    }

    pub fn is_available(&self) -> bool {
        match self.kind {
            ProviderKind::Dummy => true,
            ProviderKind::Gemini => !self.api_key().is_empty(),
        }
    }

    fn format_gemini_contents(messages: &[AiChatMessageInput]) -> Vec<Value> {
        let mut contents: Vec<Value> = Vec::new();
        for m in messages {
            let role = if m.role == "model" || m.role == "assistant" {
                "model"
            } else {
                "user"
            };
            let content = m.content.trim();
            if content.is_empty() {
                continue;
            }
            if let Some(last) = contents.last_mut()
                && last.get("role").and_then(|v| v.as_str()) == Some(role)
                && let Some(prev) = last
                    .pointer_mut("/parts/0/text")
                    .and_then(|v| v.as_str())
                    .map(String::from)
            {
                last["parts"][0]["text"] = json!(format!("{prev}\n\n{content}"));
            } else {
                contents.push(json!({
                    "role": role,
                    "parts": [{ "text": content }]
                }));
            }
        }
        while let Some(first) = contents.first() {
            if first.get("role").and_then(|v| v.as_str()) != Some("user") {
                contents.remove(0);
            } else {
                break;
            }
        }
        contents
    }

    pub async fn stream_chat(
        &self,
        messages: Vec<AiChatMessageInput>,
        system_prompt: Option<String>,
        tool_ctx: Option<ToolContext>,
        tx: mpsc::UnboundedSender<String>,
    ) {
        if matches!(self.kind, ProviderKind::Dummy) {
            let _ = tx.send("Olá! Sou o assistente de leitura com IA do Uzi Library. ".into());
            tokio::time::sleep(Duration::from_millis(50)).await;
            let _ = tx.send("Recebi seu trecho e estou pronto para auxiliar na leitura.".into());
            return;
        }

        let api_key = self.api_key();
        if api_key.is_empty() {
            let _ = tx.send(
                "A chave da API Gemini não foi configurada. Abra as Configurações (ícone de engrenagem) ou o painel de IA para inserir sua chave gratuita do Google AI Studio."
                    .into(),
            );
            return;
        }

        let mut contents = Self::format_gemini_contents(&messages);
        if contents.is_empty() {
            let _ = tx.send("[Nenhuma mensagem para processar]".into());
            return;
        }

        let primary_model = self.model();
        let fallback_model = if primary_model == "gemini-3.5-flash" {
            "gemini-3.8-flash".to_string()
        } else {
            "gemini-3.5-flash".to_string()
        };
        let mut models_to_try = vec![primary_model.clone()];
        if fallback_model != primary_model {
            models_to_try.push(fallback_model);
        }

        let mut last_error = String::new();
        for (m_idx, current_model) in models_to_try.iter().enumerate() {
            let is_last_model = m_idx + 1 == models_to_try.len();
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{current_model}:streamGenerateContent?alt=sse&key={api_key}"
            );

            let mut payload = json!({
                "contents": contents,
                "generationConfig": { "temperature": 0.7 }
            });
            if tool_ctx.is_some() {
                payload["tools"] = json!([search_book_tool_decl()]);
            }
            if let Some(ref sp) = system_prompt
                && !sp.trim().is_empty()
            {
                payload["systemInstruction"] = json!({
                    "parts": [{ "text": sp.trim() }]
                });
            }

            let mut round_num = 0;
            let max_rounds = 2;
            let mut try_next_model = false;

            while round_num <= max_rounds {
                round_num += 1;
                let mut function_call: Option<Value> = None;
                let mut model_parts: Vec<Value> = Vec::new();

                let resp = match self
                    .client
                    .post(&url)
                    .json(&payload)
                    .timeout(Duration::from_secs(60))
                    .send()
                    .await
                {
                    Ok(r) => r,
                    Err(e) => {
                        last_error = format!("[Erro na comunicação com a API Gemini: {e}]");
                        if !is_last_model {
                            try_next_model = true;
                            break;
                        }
                        let _ = tx.send(last_error);
                        return;
                    }
                };

                let status = resp.status().as_u16();
                if status != 200 {
                    let body = resp.text().await.unwrap_or_default();
                    let err_msg = serde_json::from_str::<Value>(&body)
                        .ok()
                        .and_then(|v| {
                            v.pointer("/error/message")
                                .and_then(|m| m.as_str())
                                .map(String::from)
                        })
                        .unwrap_or(body);
                    last_error = format!("[Erro na API Gemini ({status}): {err_msg}]");
                    if (status == 503 || status == 404) && !is_last_model {
                        try_next_model = true;
                        break;
                    }
                    let _ = tx.send(last_error);
                    return;
                }

                let mut stream = resp.bytes_stream();
                let mut line_buf = String::new();
                while let Some(chunk_res) = stream.next().await {
                    let Ok(chunk) = chunk_res else {
                        break;
                    };
                    line_buf.push_str(&String::from_utf8_lossy(&chunk));
                    while let Some(pos) = line_buf.find('\n') {
                        let line = line_buf[..pos].trim().to_string();
                        line_buf.drain(..=pos);
                        if let Some(data_str) = line.strip_prefix("data: ") {
                            let trimmed = data_str.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            if let Ok(val) = serde_json::from_str::<Value>(trimmed)
                                && let Some(cands) = val.get("candidates").and_then(|v| v.as_array())
                            {
                                for cand in cands {
                                    if let Some(parts) = cand
                                        .pointer("/content/parts")
                                        .and_then(|v| v.as_array())
                                    {
                                        for part in parts {
                                            if let Some(fc) = part.get("functionCall") {
                                                function_call = Some(fc.clone());
                                                model_parts = parts.clone();
                                            } else if let Some(text) =
                                                part.get("text").and_then(|v| v.as_str())
                                                && !text.is_empty()
                                            {
                                                let _ = tx.send(text.to_string());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if let (Some(fc), Some(tctx)) = (function_call, tool_ctx.as_ref()) {
                    let call_name = fc.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let call_args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                    let call_id = fc.get("id").and_then(|v| v.as_str()).map(String::from);

                    let tool_result = tctx.execute(call_name, &call_args).await;

                    // Preserve exact model parts (including thoughtSignature)
                    contents.push(json!({
                        "role": "model",
                        "parts": model_parts
                    }));

                    let mut func_resp = json!({
                        "name": call_name,
                        "response": tool_result
                    });
                    if let Some(cid) = call_id {
                        func_resp["id"] = json!(cid);
                    }
                    contents.push(json!({
                        "role": "user",
                        "parts": [{ "functionResponse": func_resp }]
                    }));
                    payload["contents"] = json!(contents);
                    continue;
                } else {
                    return;
                }
            }

            if !try_next_model {
                return;
            }
        }

        if !last_error.is_empty() {
            let _ = tx.send(last_error);
        }
    }

    pub async fn generate_chat(
        &self,
        messages: Vec<AiChatMessageInput>,
        system_prompt: Option<String>,
        tool_ctx: Option<ToolContext>,
    ) -> String {
        let (tx, mut rx) = mpsc::unbounded_channel();
        self.stream_chat(messages, system_prompt, tool_ctx, tx).await;
        let mut out = String::new();
        while let Some(chunk) = rx.recv().await {
            out.push_str(&chunk);
        }
        out
    }
}
