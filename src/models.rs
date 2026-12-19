use serde::{Deserialize, Serialize};
use serde_json::Value;

// ----------------- Core Domain Models -----------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Library {
    pub id: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub library_id: String,
    pub original_name: String,
    pub custom_name: String,
    pub icon: String,
    pub book_count: i64,
    pub sample_covers: Vec<String>,
    pub folder: String,
    pub shelf: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Book {
    pub id: String,
    pub library_id: String,
    pub folder_id: String,
    pub title: String,
    pub author: String,
    pub format: String,
    pub filename: String,
    pub size_bytes: i64,
    pub size_formatted: String,
    pub modified_time: f64,
    pub path: String,
    pub description: String,
    pub publisher: String,
    pub published_date: String,
    pub shelf: String,
    pub shelf_display: String,
    pub folder: String,
    pub folder_display: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EpubMetadata {
    pub title: String,
    pub author: String,
    pub description: String,
    pub publisher: String,
    #[serde(alias = "date")]
    pub published_date: String,
    pub spine_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserRow {
    pub slug: String,
    pub display_name: String,
    pub created_at: String,
    pub last_active_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserProfile {
    pub username: String,
    pub slug: String,
    pub created_at: String,
    pub last_active: String,
}

impl From<UserRow> for UserProfile {
    fn from(r: UserRow) -> Self {
        Self {
            username: r.display_name,
            slug: r.slug,
            created_at: r.created_at,
            last_active: r.last_active_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadingProgress {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub book_id: Option<String>,
    pub page: i64,
    pub total_pages: i64,
    pub percent: f64,
    pub zoom: f64,
    pub invert_colors: bool,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cfi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl Default for ReadingProgress {
    fn default() -> Self {
        Self {
            book_id: None,
            page: 1,
            total_pages: 1,
            percent: 0.0,
            zoom: 1.2,
            invert_colors: false,
            status: "not_started".to_string(),
            cfi: None,
            updated_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tag {
    pub id: String,
    pub name: String,
    pub color: String,
    pub library_id: String,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub book_count: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Annotation {
    pub id: String,
    pub book_id: String,
    pub page: i64,
    pub cfi: Option<String>,
    pub chapter: Option<String>,
    pub text: String,
    pub color: String,
    pub comment: String,
    pub rects: Vec<Value>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConversation {
    pub id: String,
    pub user_slug: String,
    pub book_id: String,
    pub title: String,
    pub agy_conversation_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiMessage {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    pub content: String,
    pub location: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathValidation {
    pub valid: bool,
    pub exists: bool,
    pub is_dir: bool,
    pub shelf_count: usize,
    pub folder_count: usize,
    pub book_count: usize,
    pub error: Option<String>,
    pub normalized_path: String,
}

// ----------------- API Request Payloads -----------------

#[derive(Debug, Clone, Deserialize)]
pub struct ProgressPayload {
    pub book_id: String,
    #[serde(default = "default_one")]
    pub page: i64,
    #[serde(default = "default_one")]
    pub total_pages: i64,
    pub zoom: Option<f64>,
    pub invert_colors: Option<bool>,
    pub cfi: Option<String>,
    pub percent: Option<f64>,
}

fn default_one() -> i64 {
    1
}

#[derive(Debug, Clone, Deserialize)]
pub struct ZoomPayload {
    pub book_id: String,
    pub zoom: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NightModePayload {
    pub book_id: String,
    pub invert_colors: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StatusPayload {
    pub book_id: String,
    pub status: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RenameShelfPayload {
    pub shelf_id: Option<String>,
    pub folder_id: Option<String>,
    pub custom_name: String,
    pub library_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SetShelfIconPayload {
    pub shelf_id: Option<String>,
    pub folder_id: Option<String>,
    pub icon: String,
    pub library_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ToggleFavoritePayload {
    pub book_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SettingsPayload {
    pub library_path: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DisplaySettingsPayload {
    pub show_file_extension: Option<bool>,
    pub book_animations: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ValidatePathPayload {
    pub path: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AddLibraryPayload {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub set_active: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateLibraryPayload {
    pub name: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SetActiveLibraryPayload {
    pub library_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AnnotationPayload {
    pub book_id: String,
    pub page: Option<i64>,
    pub cfi: Option<String>,
    pub chapter: Option<String>,
    pub text: String,
    #[serde(default = "default_yellow")]
    pub color: String,
    pub comment: Option<String>,
    pub rects: Option<Vec<Value>>,
}

fn default_yellow() -> String {
    "yellow".to_string()
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateAnnotationPayload {
    pub comment: Option<String>,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TranslatePayload {
    pub text: String,
    pub target_lang: Option<String>,
    pub source_lang: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateTagPayload {
    pub name: String,
    pub color: Option<String>,
    pub library_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateTagPayload {
    pub name: Option<String>,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SetBookTagsPayload {
    pub tag_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ToggleBookTagPayload {
    pub tag_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UserPayload {
    pub username: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatMessageInput {
    #[serde(default = "default_user_role")]
    pub role: String,
    pub content: String,
}

fn default_user_role() -> String {
    "user".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiContextSnippet {
    pub text: String,
    pub location: Option<String>,
    pub page: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AiChatPayload {
    pub messages: Vec<AiChatMessageInput>,
    pub conversation_id: Option<String>,
    pub book_id: Option<String>,
    pub book_title: Option<String>,
    pub book_author: Option<String>,
    pub location: Option<String>,
    pub page: Option<i64>,
    pub contexts: Option<Vec<AiContextSnippet>>,
    #[allow(dead_code)]
    pub stream: Option<bool>,
    pub system_prompt: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AiSettingsPayload {
    pub api_key: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AiTtsPayload {
    pub text: String,
    pub voice: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateAiConversationPayload {
    pub book_id: String,
    pub title: Option<String>,
    pub location: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateAiConversationPayload {
    pub title: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RecordActivityPayload {
    pub book_id: String,
    pub date: Option<String>,
    #[serde(default)]
    pub pages: Vec<i64>,
    #[serde(default)]
    pub reading_time_seconds: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SetGoalPayload {
    pub daily_pages_goal: i64,
}
