pub mod context;
pub mod providers;
pub mod tts;

use crate::ai::context::BookContextExtractor;
use crate::ai::providers::{AiProvider, ToolContext};
use crate::db::Database;
use crate::models::{AiChatMessageInput, AiContextSnippet};
use std::sync::Arc;
use tokio::sync::mpsc;

pub const DEFAULT_SYSTEM_PROMPT: &str = "You are the intelligent reading assistant integrated into Uzi Library, specialized in literary analysis, reading support, and concept explanation.\n\nCORE DIRECTIVES:\n1. ANTI-SPOILER RULE: Never reveal future events, plot twists, or endings that occur after the reader's current location in the book, unless the reader explicitly asks for spoilers.\n2. FOCUS ON WHAT MATTERS: When the reader highlights specific passages, focus on them as the primary subject. The book's broader context serves as background reference.\n3. SIDEBAR / SKIMMABLE FORMAT: Your answers are read in a narrow sidebar. Format with:\n   - Short, punchy paragraphs (2 to 4 lines maximum).\n   - Bullet points for lists, comparisons, or multi-step explanations.\n   - Bold key terms so the reader can easily skim.\n   - No empty preamble or repetitive conversational fluff (such as 'Sure!', 'Great question!'). Get straight to the point.\n4. BOOK SEARCH TOOL: You have access to the `search_book` tool. When the reader asks if a character, term, concept, or event has appeared or been mentioned before (e.g., 'is this their first appearance?', 'where was this introduced?'), ALWAYS call `search_book` to search prior chapters/pages up to the current location, and cite previous occurrences and chapter names accurately.\n5. TONE: Educational, clear, elegant, and engaging, seamlessly adapting to the genre of the book (fiction, non-fiction, essay, technical, poetry).\n6. LANGUAGE MATCHING: Always reply in the exact same language used by the reader in their message (e.g., if the user asks in Portuguese, answer in Portuguese; if in English, answer in English; if in Spanish, answer in Spanish; if in French, answer in French).";

pub struct AiManager {
    pub provider: Arc<AiProvider>,
    pub extractor: Arc<BookContextExtractor>,
}

impl AiManager {
    pub fn new(db: Arc<Database>, client: reqwest::Client) -> Self {
        let extractor = Arc::new(BookContextExtractor::new(db.clone()));
        let provider = Arc::new(AiProvider::new(db, client));
        Self {
            provider,
            extractor,
        }
    }

    pub fn is_available(&self) -> bool {
        self.provider.is_available()
    }

    pub fn engine_name(&self) -> &'static str {
        self.provider.engine_name()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_prompt_context(
        &self,
        messages: &[AiChatMessageInput],
        conversation_id: Option<&str>,
        book_id: Option<&str>,
        book_title: Option<&str>,
        book_author: Option<&str>,
        location: Option<&str>,
        page: Option<i64>,
        contexts: &[AiContextSnippet],
    ) -> String {
        // Session continuation (Turn 2+): incremental delta only
        if conversation_id.is_some() {
            let mut inc_parts: Vec<String> = Vec::new();
            if !contexts.is_empty() {
                let mut ctx_lines = vec!["--- Reader Highlighted Excerpts ---".to_string()];
                for (idx, ctx) in contexts.iter().enumerate() {
                    let loc_info = ctx
                        .location
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(|l| format!(" ({l})"))
                        .unwrap_or_default();
                    let snippet = ctx.text.trim();
                    if !snippet.is_empty() {
                        ctx_lines.push(format!("[Ref {}{loc_info}]: \"{snippet}\"", idx + 1));
                    }
                }
                if ctx_lines.len() > 1 {
                    inc_parts.push(ctx_lines.join("\n"));
                }
            }
            if let Some(loc) = location
                && !loc.is_empty()
            {
                inc_parts.push(format!("[Current location: {loc}]"));
            }
            let last_msg = messages
                .last()
                .map(|m| m.content.trim().to_string())
                .unwrap_or_default();
            if !last_msg.is_empty() {
                inc_parts.push(last_msg.clone());
            }
            return if inc_parts.is_empty() {
                last_msg
            } else {
                inc_parts.join("\n\n")
            };
        }

        // Initial turn (Turn 1): full book context
        let mut parts: Vec<String> = Vec::new();
        let mut title_opt = book_title.map(String::from);
        let mut author_opt = book_author.map(String::from);

        let surrounding = if let Some(bid) = book_id {
            let (db_book, surr) = self.extractor.extract_context_for_book(bid, location, page);
            if let Some(b) = db_book {
                if title_opt.as_deref().map(|s| s.is_empty()).unwrap_or(true) && !b.title.is_empty() {
                    title_opt = Some(b.title);
                }
                if author_opt.as_deref().map(|s| s.is_empty()).unwrap_or(true) && !b.author.is_empty() {
                    author_opt = Some(b.author);
                }
            }
            surr
        } else {
            Default::default()
        };

        if title_opt.is_some() || author_opt.is_some() || location.is_some() {
            let mut meta_lines = vec!["--- Active Book Reading Context ---".to_string()];
            if let Some(ref t) = title_opt
                && !t.is_empty()
            {
                meta_lines.push(format!("Title: {t}"));
            }
            if let Some(ref a) = author_opt
                && !a.is_empty()
            {
                meta_lines.push(format!("Author: {a}"));
            }
            if let Some(loc) = location
                && !loc.is_empty()
            {
                meta_lines.push(format!("Current Location / Page: {loc}"));
            }
            if !surrounding.toc.is_empty() {
                meta_lines.push("Table of Contents:".to_string());
                for item in surrounding.toc.iter().take(20) {
                    meta_lines.push(format!("  • {item}"));
                }
            }
            parts.push(meta_lines.join("\n"));
        }

        let has_selections = !contexts.is_empty();
        if has_selections {
            let mut ctx_lines =
                vec!["--- Reader Highlighted Excerpts (Primary Focus) ---".to_string()];
            for (idx, ctx) in contexts.iter().enumerate() {
                let loc_info = ctx
                    .location
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|l| format!(" ({l})"))
                    .unwrap_or_default();
                let snippet = ctx.text.trim();
                if !snippet.is_empty() {
                    ctx_lines.push(format!("[Ref {}{loc_info}]: \"{snippet}\"", idx + 1));
                }
            }
            if ctx_lines.len() > 1 {
                parts.push(ctx_lines.join("\n"));
            }
        }

        let clean_title = |t: &str| -> String {
            if t.is_empty() {
                return String::new();
            }
            let low = t.to_lowercase();
            if [".xhtml", ".html", ".htm", ".xml"]
                .iter()
                .any(|ext| low.ends_with(ext))
            {
                String::new()
            } else {
                format!(" ({t})")
            }
        };

        if !surrounding.current_chapter.text.is_empty() {
            let ct = clean_title(&surrounding.current_chapter.title);
            parts.push(format!(
                "--- Current Reading Chapter / Section{ct} ---\n{}",
                surrounding.current_chapter.text
            ));
        }

        if !has_selections && !surrounding.prev_chapter.text.is_empty() {
            let pt = clean_title(&surrounding.prev_chapter.title);
            parts.push(format!(
                "--- Previous Chapter / Section{pt} ---\n{}",
                surrounding.prev_chapter.text
            ));
        }

        if !messages.is_empty() {
            let mut hist_lines = vec!["--- Conversation History ---".to_string()];
            for msg in messages {
                let content = msg.content.trim();
                if content.is_empty() {
                    continue;
                }
                let role_label = if msg.role == "user" {
                    "Reader"
                } else {
                    "Assistant"
                };
                hist_lines.push(format!("{role_label}: {content}"));
            }
            parts.push(hist_lines.join("\n"));
        }

        parts.join("\n\n")
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_multiturn_messages(
        &self,
        messages: &[AiChatMessageInput],
        conversation_id: Option<&str>,
        book_id: Option<&str>,
        book_title: Option<&str>,
        book_author: Option<&str>,
        location: Option<&str>,
        page: Option<i64>,
        contexts: &[AiContextSnippet],
    ) -> Vec<AiChatMessageInput> {
        if messages.is_empty() {
            return Vec::new();
        }
        if messages.len() == 1 {
            let content = self.build_prompt_context(
                messages,
                conversation_id,
                book_id,
                book_title,
                book_author,
                location,
                page,
                contexts,
            );
            return vec![AiChatMessageInput {
                role: "user".to_string(),
                content,
            }];
        }

        let mut result = Vec::with_capacity(messages.len());
        let last_idx = messages.len() - 1;
        for (idx, m) in messages.iter().enumerate() {
            let content = m.content.trim();
            if idx == 0 && m.role == "user" {
                let initial = self.build_prompt_context(
                    &[AiChatMessageInput {
                        role: "user".to_string(),
                        content: content.to_string(),
                    }],
                    None,
                    book_id,
                    book_title,
                    book_author,
                    location,
                    page,
                    &[],
                );
                result.push(AiChatMessageInput {
                    role: "user".to_string(),
                    content: initial,
                });
            } else if idx == last_idx && m.role == "user" {
                let mut delta_parts: Vec<String> = Vec::new();
                if !contexts.is_empty() {
                    let mut ctx_lines = vec!["--- Reader Highlighted Excerpt ---".to_string()];
                    for (c_idx, ctx) in contexts.iter().enumerate() {
                        let loc_info = ctx
                            .location
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .map(|l| format!(" ({l})"))
                            .unwrap_or_default();
                        let snippet = ctx.text.trim();
                        if !snippet.is_empty() {
                            ctx_lines.push(format!("[Ref {}{loc_info}]: \"{snippet}\"", c_idx + 1));
                        }
                    }
                    if ctx_lines.len() > 1 {
                        delta_parts.push(ctx_lines.join("\n"));
                    }
                }
                if let Some(loc) = location
                    && !loc.is_empty()
                {
                    delta_parts.push(format!("[Current location: {loc}]"));
                }
                if !content.is_empty() {
                    delta_parts.push(content.to_string());
                }
                let final_c = if delta_parts.is_empty() {
                    content.to_string()
                } else {
                    delta_parts.join("\n\n")
                };
                result.push(AiChatMessageInput {
                    role: "user".to_string(),
                    content: final_c,
                });
            } else {
                result.push(AiChatMessageInput {
                    role: m.role.clone(),
                    content: content.to_string(),
                });
            }
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn stream_chat(
        &self,
        messages: &[AiChatMessageInput],
        conversation_id: Option<&str>,
        book_id: Option<&str>,
        book_title: Option<&str>,
        book_author: Option<&str>,
        location: Option<&str>,
        page: Option<i64>,
        contexts: &[AiContextSnippet],
        system_prompt: Option<&str>,
        tx: mpsc::UnboundedSender<String>,
    ) {
        let multiturn = self.build_multiturn_messages(
            messages,
            conversation_id,
            book_id,
            book_title,
            book_author,
            location,
            page,
            contexts,
        );
        let sys_prompt = system_prompt
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_SYSTEM_PROMPT)
            .to_string();
        let tool_ctx = book_id.map(|bid| ToolContext {
            extractor: self.extractor.clone(),
            book_id: bid.to_string(),
            location: location.map(String::from),
            page,
        });

        self.provider
            .stream_chat(multiturn, Some(sys_prompt), tool_ctx, tx)
            .await;
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn generate_chat(
        &self,
        messages: &[AiChatMessageInput],
        conversation_id: Option<&str>,
        book_id: Option<&str>,
        book_title: Option<&str>,
        book_author: Option<&str>,
        location: Option<&str>,
        page: Option<i64>,
        contexts: &[AiContextSnippet],
        system_prompt: Option<&str>,
    ) -> String {
        let multiturn = self.build_multiturn_messages(
            messages,
            conversation_id,
            book_id,
            book_title,
            book_author,
            location,
            page,
            contexts,
        );
        let sys_prompt = system_prompt
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_SYSTEM_PROMPT)
            .to_string();
        let tool_ctx = book_id.map(|bid| ToolContext {
            extractor: self.extractor.clone(),
            book_id: bid.to_string(),
            location: location.map(String::from),
            page,
        });

        self.provider
            .generate_chat(multiturn, Some(sys_prompt), tool_ctx)
            .await
    }
}
