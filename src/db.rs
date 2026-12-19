use crate::crypto::{decrypt_secret, encrypt_secret};
use crate::models::{
    AiConversation, AiMessage, Annotation, Book, EpubMetadata, Folder, Library, ReadingProgress,
    Tag, UserRow,
};
use chrono::{Duration, Local, NaiveDate, Utc};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

pub const VALID_TAG_COLORS: &[&str] = &[
    "amber", "emerald", "sky", "purple", "rose", "indigo", "orange", "slate",
];

const SENSITIVE_SETTINGS: &[&str] = &["gemini_api_key"];

fn now_local_iso() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S%.6f").to_string()
}

fn now_utc_iso() -> String {
    Utc::now().to_rfc3339()
}

pub fn normalize_username(username: Option<&str>) -> (String, String) {
    static BAD_CHARS: OnceLock<Regex> = OnceLock::new();
    let re = BAD_CHARS
        .get_or_init(|| Regex::new(r#"[\/\\:*?"<>|\x00-\x1f]"#).expect("valid username regex"));

    let raw = username.unwrap_or("").trim();
    if raw.is_empty() {
        return ("default".to_string(), "Default".to_string());
    }
    let replaced = re.replace_all(raw, "_");
    let slug = replaced
        .trim_matches(|c: char| matches!(c, ' ' | '.' | '_' | '-'))
        .to_lowercase();
    if slug.is_empty() {
        ("default".to_string(), raw.to_string())
    } else {
        (slug, raw.to_string())
    }
}

pub fn sanitize_cfi_range(cfi: Option<&str>, text: Option<&str>) -> Option<String> {
    static CFI_RE: OnceLock<Regex> = OnceLock::new();
    let cfi_str = cfi?;
    let clean_text = text.unwrap_or("").trim();
    let text_len = clean_text.chars().count();
    if text_len <= 1 {
        return Some(cfi_str.to_string());
    }
    let re = CFI_RE.get_or_init(|| {
        Regex::new(r",(/\d+:0),(/(\d+)):1\)$").expect("valid cfi regex")
    });
    if let Some(caps) = re.captures(cfi_str) {
        let m = caps.get(0).unwrap();
        let start_part = &caps[1];
        let end_prefix = &caps[2];
        return Some(format!(
            "{},{},{}:{})",
            &cfi_str[..m.start()],
            start_part,
            end_prefix,
            text_len
        ));
    }
    Some(cfi_str.to_string())
}

pub struct Database {
    pub db_path: PathBuf,
    conn: Mutex<Connection>,
}

impl Database {
    pub fn open(db_path: impl AsRef<Path>, seed_default_library: bool) -> Result<Self, String> {
        let path = db_path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating DB parent dir: {e}"))?;
        }

        let conn = Connection::open(&path)
            .map_err(|e| format!("Failed opening SQLite DB at {}: {e}", path.display()))?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;",
        )
        .map_err(|e| format!("Failed setting SQLite pragmas: {e}"))?;

        let db = Self {
            db_path: path,
            conn: Mutex::new(conn),
        };
        db.init_schema(seed_default_library)?;
        Ok(db)
    }

    fn init_schema(&self, seed_default_library: bool) -> Result<(), String> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS libraries (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                path TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS folders (
                id TEXT NOT NULL,
                library_id TEXT NOT NULL,
                original_name TEXT NOT NULL,
                custom_name TEXT DEFAULT '',
                icon TEXT DEFAULT '',
                book_count INTEGER DEFAULT 0,
                sample_covers TEXT DEFAULT '[]',
                PRIMARY KEY (library_id, id)
            );

            CREATE TABLE IF NOT EXISTS folder_aliases (
                library_id TEXT NOT NULL,
                folder_id TEXT NOT NULL,
                custom_name TEXT NOT NULL,
                PRIMARY KEY (library_id, folder_id)
            );

            CREATE TABLE IF NOT EXISTS folder_icons (
                library_id TEXT NOT NULL,
                folder_id TEXT NOT NULL,
                icon TEXT NOT NULL,
                PRIMARY KEY (library_id, folder_id)
            );

            CREATE TABLE IF NOT EXISTS books (
                id TEXT NOT NULL,
                library_id TEXT NOT NULL,
                folder_id TEXT NOT NULL,
                title TEXT NOT NULL,
                author TEXT DEFAULT '',
                format TEXT NOT NULL,
                filename TEXT NOT NULL,
                size_bytes INTEGER DEFAULT 0,
                size_formatted TEXT DEFAULT '',
                modified_time REAL DEFAULT 0.0,
                path TEXT NOT NULL,
                description TEXT DEFAULT '',
                publisher TEXT DEFAULT '',
                published_date TEXT DEFAULT '',
                PRIMARY KEY (library_id, id)
            );

            CREATE TABLE IF NOT EXISTS epub_metadata (
                cache_key TEXT PRIMARY KEY,
                title TEXT DEFAULT '',
                author TEXT DEFAULT '',
                description TEXT DEFAULT '',
                publisher TEXT DEFAULT '',
                published_date TEXT DEFAULT '',
                spine_count INTEGER DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS users (
                slug TEXT PRIMARY KEY,
                display_name TEXT NOT NULL,
                created_at TEXT NOT NULL,
                last_active_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS reading_progress (
                user_slug TEXT NOT NULL,
                book_id TEXT NOT NULL,
                page INTEGER NOT NULL DEFAULT 1,
                total_pages INTEGER NOT NULL DEFAULT 1,
                percent REAL NOT NULL DEFAULT 0.0,
                zoom REAL NOT NULL DEFAULT 1.2,
                invert_colors INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'not_started',
                cfi TEXT,
                updated_at TEXT,
                PRIMARY KEY (user_slug, book_id)
            );

            CREATE TABLE IF NOT EXISTS favorites (
                user_slug TEXT NOT NULL,
                book_id TEXT NOT NULL,
                created_at TEXT NOT NULL,
                PRIMARY KEY (user_slug, book_id)
            );

            CREATE TABLE IF NOT EXISTS tags (
                id TEXT PRIMARY KEY,
                user_slug TEXT NOT NULL,
                name TEXT NOT NULL,
                color TEXT NOT NULL DEFAULT 'amber',
                library_id TEXT NOT NULL DEFAULT 'default',
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS book_tags (
                user_slug TEXT NOT NULL,
                book_id TEXT NOT NULL,
                tag_id TEXT NOT NULL,
                PRIMARY KEY (user_slug, book_id, tag_id)
            );

            CREATE TABLE IF NOT EXISTS annotations (
                id TEXT PRIMARY KEY,
                user_slug TEXT NOT NULL,
                book_id TEXT NOT NULL,
                page INTEGER NOT NULL DEFAULT 1,
                cfi TEXT,
                chapter TEXT,
                text TEXT DEFAULT '',
                color TEXT DEFAULT 'yellow',
                comment TEXT DEFAULT '',
                rects TEXT DEFAULT '[]',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS lookups (
                lookup_type TEXT NOT NULL,
                lookup_key TEXT NOT NULL,
                payload TEXT NOT NULL,
                PRIMARY KEY (lookup_type, lookup_key)
            );

            CREATE TABLE IF NOT EXISTS ai_conversations (
                id TEXT PRIMARY KEY,
                user_slug TEXT NOT NULL,
                book_id TEXT NOT NULL,
                title TEXT NOT NULL,
                agy_conversation_id TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS ai_messages (
                id TEXT PRIMARY KEY,
                conversation_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                location TEXT DEFAULT '',
                created_at TEXT NOT NULL,
                FOREIGN KEY(conversation_id) REFERENCES ai_conversations(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS daily_reading_activity (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_slug TEXT NOT NULL,
                date TEXT NOT NULL,
                book_id TEXT NOT NULL,
                pages_read INTEGER NOT NULL DEFAULT 0,
                reading_time_seconds INTEGER NOT NULL DEFAULT 0,
                pages_json TEXT DEFAULT '[]',
                updated_at TEXT NOT NULL,
                UNIQUE(user_slug, date, book_id)
            );

            CREATE TABLE IF NOT EXISTS user_goals (
                user_slug TEXT PRIMARY KEY,
                daily_pages_goal INTEGER NOT NULL DEFAULT 10,
                updated_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_books_folder ON books (library_id, folder_id);
            CREATE INDEX IF NOT EXISTS idx_progress_updated ON reading_progress (user_slug, updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_activity_user_date ON daily_reading_activity (user_slug, date);
            CREATE INDEX IF NOT EXISTS idx_favorites_created ON favorites (user_slug, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_tags_user_lib ON tags (user_slug, library_id, name);
            CREATE INDEX IF NOT EXISTS idx_book_tags_user_book ON book_tags (user_slug, book_id);
            CREATE INDEX IF NOT EXISTS idx_book_tags_user_tag ON book_tags (user_slug, tag_id);
            CREATE INDEX IF NOT EXISTS idx_annotations_book ON annotations (user_slug, book_id, page);
            CREATE INDEX IF NOT EXISTS idx_ai_conversations_user_book ON ai_conversations (user_slug, book_id, updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_ai_messages_conv ON ai_messages (conversation_id, created_at ASC);
            "#,
        )
        .map_err(|e| format!("Failed initializing schema: {e}"))?;

        let _ = conn.execute(
            "INSERT OR IGNORE INTO settings (key, value) VALUES ('show_file_extension', '1')",
            [],
        );
        let _ = conn.execute(
            "INSERT OR IGNORE INTO settings (key, value) VALUES ('book_animations', '1')",
            [],
        );

        let user_count: i64 = conn
            .query_row("SELECT count(*) FROM users", [], |r| r.get(0))
            .unwrap_or(0);
        if user_count == 0 {
            let now = now_local_iso();
            let _ = conn.execute(
                "INSERT OR IGNORE INTO users (slug, display_name, created_at, last_active_at) VALUES (?1, ?2, ?3, ?4)",
                params!["andreusd", "Andreusd", now, now],
            );
        }

        if seed_default_library {
            let lib_count: i64 = conn
                .query_row("SELECT count(*) FROM libraries", [], |r| r.get(0))
                .unwrap_or(0);
            if lib_count == 0 {
                let home = std::env::var("HOME").unwrap_or_default();
                let candidates = [
                    PathBuf::from("/home/andreusd/Documents/Livros/Livros-Tecnicos"),
                    PathBuf::from(&home).join("Documents/Livros/Livros-Tecnicos"),
                    PathBuf::from(&home).join("Books"),
                    PathBuf::from(&home).join("Documents/Books"),
                ];
                if let Some(found) = candidates.into_iter().find(|p| p.is_dir()) {
                    let _ = conn.execute(
                        "INSERT OR IGNORE INTO libraries (id, name, path) VALUES (?1, ?2, ?3)",
                        params!["default", "TechnicalBooks", found.to_string_lossy().as_ref()],
                    );
                }
            }
        }

        Ok(())
    }

    // ----------------- Libraries -----------------

    pub fn get_libraries(&self) -> Vec<Library> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare("SELECT id, name, path FROM libraries ORDER BY rowid ASC")
        {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map([], |r| {
            Ok(Library {
                id: r.get(0)?,
                name: r.get(1)?,
                path: r.get(2)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn get_library(&self, lib_id: &str) -> Option<Library> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, name, path FROM libraries WHERE id = ?1",
            params![lib_id],
            |r| {
                Ok(Library {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    path: r.get(2)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn add_library(&self, lib_id: &str, name: &str, path: &str) -> Library {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO libraries (id, name, path) VALUES (?1, ?2, ?3)",
            params![lib_id, name, path],
        );
        Library {
            id: lib_id.to_string(),
            name: name.to_string(),
            path: path.to_string(),
        }
    }

    pub fn update_library(
        &self,
        lib_id: &str,
        name: Option<&str>,
        path: Option<&str>,
    ) -> Option<Library> {
        let conn = self.conn.lock().unwrap();
        let cur: Library = conn
            .query_row(
                "SELECT id, name, path FROM libraries WHERE id = ?1",
                params![lib_id],
                |r| {
                    Ok(Library {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        path: r.get(2)?,
                    })
                },
            )
            .optional()
            .ok()??;

        let new_name = name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cur.name)
            .to_string();
        let new_path = path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cur.path)
            .to_string();

        let _ = conn.execute(
            "UPDATE libraries SET name = ?1, path = ?2 WHERE id = ?3",
            params![new_name, new_path, lib_id],
        );
        Some(Library {
            id: lib_id.to_string(),
            name: new_name,
            path: new_path,
        })
    }

    pub fn delete_library(&self, lib_id: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn
            .query_row("SELECT count(*) FROM libraries", [], |r| r.get(0))
            .unwrap_or(0);
        if count <= 1 {
            return false;
        }
        let deleted = conn
            .execute("DELETE FROM libraries WHERE id = ?1", params![lib_id])
            .unwrap_or(0);
        let _ = conn.execute("DELETE FROM folders WHERE library_id = ?1", params![lib_id]);
        let _ = conn.execute(
            "DELETE FROM folder_aliases WHERE library_id = ?1",
            params![lib_id],
        );
        let _ = conn.execute(
            "DELETE FROM folder_icons WHERE library_id = ?1",
            params![lib_id],
        );
        let _ = conn.execute("DELETE FROM books WHERE library_id = ?1", params![lib_id]);
        deleted > 0
    }

    // ----------------- Settings -----------------

    pub fn get_setting_str(&self, key: &str) -> Option<String> {
        let conn = self.conn.lock().unwrap();
        let raw: Option<String> = conn
            .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| {
                r.get(0)
            })
            .optional()
            .ok()
            .flatten();
        raw.map(|v| {
            if SENSITIVE_SETTINGS.contains(&key) {
                decrypt_secret(&v)
            } else {
                v
            }
        })
    }

    pub fn get_setting_bool(&self, key: &str, default: bool) -> bool {
        match self.get_setting_str(key).as_deref() {
            Some("1" | "true" | "True") => true,
            Some("0" | "false" | "False") => false,
            _ => default,
        }
    }

    pub fn set_setting_str(&self, key: &str, value: &str) {
        let val_str = if SENSITIVE_SETTINGS.contains(&key) {
            if value.is_empty() {
                String::new()
            } else {
                encrypt_secret(value)
            }
        } else {
            value.to_string()
        };
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![key, val_str],
        );
    }

    pub fn set_setting_bool(&self, key: &str, value: bool) -> bool {
        self.set_setting_str(key, if value { "1" } else { "0" });
        value
    }

    // ----------------- Folders & Books (Catalog) -----------------

    fn get_folder_alias_inner(conn: &Connection, library_id: &str, folder_id: &str) -> String {
        if let Ok(Some(alias)) = conn
            .query_row(
                "SELECT custom_name FROM folder_aliases WHERE library_id = ?1 AND folder_id = ?2",
                params![library_id, folder_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            && !alias.is_empty()
        {
            return alias;
        }
        if let Ok(Some((custom, orig))) = conn
            .query_row(
                "SELECT custom_name, original_name FROM folders WHERE library_id = ?1 AND id = ?2",
                params![library_id, folder_id],
                |r| Ok((r.get::<_, String>(0).unwrap_or_default(), r.get::<_, String>(1).unwrap_or_default())),
            )
            .optional()
        {
            if !custom.is_empty() {
                return custom;
            }
            if !orig.is_empty() {
                return orig;
            }
        }
        if folder_id == "_general" {
            return "General".to_string();
        }
        folder_id.replace('-', " ").trim().to_string()
    }

    fn get_folder_icon_inner(conn: &Connection, library_id: &str, folder_id: &str) -> String {
        if let Ok(Some(icon)) = conn
            .query_row(
                "SELECT icon FROM folder_icons WHERE library_id = ?1 AND folder_id = ?2",
                params![library_id, folder_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            && !icon.is_empty()
        {
            return icon;
        }
        if let Ok(Some(icon)) = conn
            .query_row(
                "SELECT icon FROM folders WHERE library_id = ?1 AND id = ?2",
                params![library_id, folder_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            && !icon.is_empty()
        {
            return icon;
        }
        if folder_id == "_general" {
            "BookOpen".to_string()
        } else {
            String::new()
        }
    }

    pub fn get_folder_alias(&self, library_id: &str, folder_id: &str) -> String {
        let conn = self.conn.lock().unwrap();
        Self::get_folder_alias_inner(&conn, library_id, folder_id)
    }

    pub fn set_folder_alias(&self, library_id: &str, folder_id: &str, custom_name: &str) -> String {
        let clean = custom_name.trim();
        let conn = self.conn.lock().unwrap();
        if !clean.is_empty() {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO folder_aliases (library_id, folder_id, custom_name) VALUES (?1, ?2, ?3)",
                params![library_id, folder_id, clean],
            );
            let _ = conn.execute(
                "UPDATE folders SET custom_name = ?1 WHERE library_id = ?2 AND id = ?3",
                params![clean, library_id, folder_id],
            );
        } else {
            let _ = conn.execute(
                "DELETE FROM folder_aliases WHERE library_id = ?1 AND folder_id = ?2",
                params![library_id, folder_id],
            );
            let _ = conn.execute(
                "UPDATE folders SET custom_name = '' WHERE library_id = ?1 AND id = ?2",
                params![library_id, folder_id],
            );
        }
        Self::get_folder_alias_inner(&conn, library_id, folder_id)
    }

    pub fn set_folder_icon(&self, library_id: &str, folder_id: &str, icon: &str) -> String {
        let trimmed = icon.trim();
        let clean_icon = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("folder") {
            ""
        } else {
            trimmed
        };
        let conn = self.conn.lock().unwrap();
        if !clean_icon.is_empty() {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO folder_icons (library_id, folder_id, icon) VALUES (?1, ?2, ?3)",
                params![library_id, folder_id, clean_icon],
            );
            let _ = conn.execute(
                "UPDATE folders SET icon = ?1 WHERE library_id = ?2 AND id = ?3",
                params![clean_icon, library_id, folder_id],
            );
        } else {
            let _ = conn.execute(
                "DELETE FROM folder_icons WHERE library_id = ?1 AND folder_id = ?2",
                params![library_id, folder_id],
            );
            let _ = conn.execute(
                "UPDATE folders SET icon = '' WHERE library_id = ?1 AND id = ?2",
                params![library_id, folder_id],
            );
        }
        clean_icon.to_string()
    }

    pub fn get_folders(&self, library_id: &str) -> Vec<Folder> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT id, library_id, original_name, custom_name, icon, book_count, sample_covers FROM folders WHERE library_id = ?1",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let raw_rows: Vec<(String, String, String, String, String, i64, String)> = stmt
            .query_map(params![library_id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    r.get::<_, i64>(5).unwrap_or(0),
                    r.get::<_, Option<String>>(6)?.unwrap_or_else(|| "[]".to_string()),
                ))
            })
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default();

        raw_rows
            .into_iter()
            .map(|(fid, lib_id, orig_name, _custom, _icon, book_count, sample_json)| {
                let sample_covers: Vec<String> =
                    serde_json::from_str(&sample_json).unwrap_or_default();
                let alias = Self::get_folder_alias_inner(&conn, library_id, &fid);
                let icon = Self::get_folder_icon_inner(&conn, library_id, &fid);
                let custom_name = if alias != orig_name {
                    alias.clone()
                } else {
                    String::new()
                };
                Folder {
                    id: fid.clone(),
                    library_id: lib_id,
                    original_name: orig_name,
                    custom_name,
                    icon,
                    book_count,
                    sample_covers,
                    folder: fid.clone(),
                    shelf: fid,
                    name: alias,
                }
            })
            .collect()
    }

    pub fn save_catalog(&self, library_id: &str, folders: &[Folder], books: &[Book]) {
        let mut conn = self.conn.lock().unwrap();
        let tx = match conn.transaction() {
            Ok(t) => t,
            Err(_) => return,
        };
        let _ = tx.execute("DELETE FROM folders WHERE library_id = ?1", params![library_id]);
        for f in folders {
            let c_name = Self::get_folder_alias_inner(&tx, library_id, &f.id);
            let c_icon = Self::get_folder_icon_inner(&tx, library_id, &f.id);
            let sample_json = serde_json::to_string(&f.sample_covers).unwrap_or_else(|_| "[]".into());
            let _ = tx.execute(
                "INSERT OR REPLACE INTO folders (id, library_id, original_name, custom_name, icon, book_count, sample_covers)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    f.id,
                    library_id,
                    f.original_name,
                    c_name,
                    c_icon,
                    f.book_count,
                    sample_json
                ],
            );
        }

        let _ = tx.execute("DELETE FROM books WHERE library_id = ?1", params![library_id]);
        for b in books {
            let _ = tx.execute(
                "INSERT OR REPLACE INTO books
                 (id, library_id, folder_id, title, author, format, filename, size_bytes, size_formatted, modified_time, path, description, publisher, published_date)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    b.id,
                    library_id,
                    b.folder_id,
                    b.title,
                    b.author,
                    b.format,
                    b.filename,
                    b.size_bytes,
                    b.size_formatted,
                    b.modified_time,
                    b.path,
                    b.description,
                    b.publisher,
                    b.published_date
                ],
            );
        }
        let _ = tx.commit();
    }

    fn map_book_row(conn: &Connection, r: &rusqlite::Row<'_>) -> rusqlite::Result<Book> {
        let id: String = r.get("id")?;
        let library_id: String = r.get("library_id")?;
        let folder_id: String = r.get("folder_id")?;
        let disp = Self::get_folder_alias_inner(conn, &library_id, &folder_id);
        Ok(Book {
            id,
            library_id,
            folder_id: folder_id.clone(),
            title: r.get::<_, String>("title").unwrap_or_default(),
            author: r.get::<_, Option<String>>("author")?.unwrap_or_default(),
            format: r.get::<_, String>("format").unwrap_or_else(|_| "pdf".into()),
            filename: r.get::<_, String>("filename").unwrap_or_default(),
            size_bytes: r.get::<_, i64>("size_bytes").unwrap_or(0),
            size_formatted: r.get::<_, Option<String>>("size_formatted")?.unwrap_or_default(),
            modified_time: r.get::<_, f64>("modified_time").unwrap_or(0.0),
            path: r.get::<_, String>("path").unwrap_or_default(),
            description: r.get::<_, Option<String>>("description")?.unwrap_or_default(),
            publisher: r.get::<_, Option<String>>("publisher")?.unwrap_or_default(),
            published_date: r.get::<_, Option<String>>("published_date")?.unwrap_or_default(),
            shelf: folder_id.clone(),
            shelf_display: disp.clone(),
            folder: folder_id,
            folder_display: disp,
        })
    }

    pub fn get_books(&self, library_id: &str, folder_filter: Option<&str>) -> Vec<Book> {
        let conn = self.conn.lock().unwrap();
        let sql = if folder_filter.is_some() {
            "SELECT * FROM books WHERE library_id = ?1 AND folder_id = ?2 ORDER BY title COLLATE NOCASE ASC"
        } else {
            "SELECT * FROM books WHERE library_id = ?1 ORDER BY title COLLATE NOCASE ASC"
        };
        let mut stmt = match conn.prepare(sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        if let Some(ff) = folder_filter {
            stmt.query_map(params![library_id, ff], |r| Self::map_book_row(&conn, r))
                .map(|it| it.filter_map(Result::ok).collect())
                .unwrap_or_default()
        } else {
            stmt.query_map(params![library_id], |r| Self::map_book_row(&conn, r))
                .map(|it| it.filter_map(Result::ok).collect())
                .unwrap_or_default()
        }
    }

    pub fn find_book(&self, book_id: &str, library_id: Option<&str>) -> Option<Book> {
        let conn = self.conn.lock().unwrap();
        if let Some(lid) = library_id
            && let Ok(Some(b)) = conn
                .query_row(
                    "SELECT * FROM books WHERE library_id = ?1 AND id = ?2",
                    params![lid, book_id],
                    |r| Self::map_book_row(&conn, r),
                )
                .optional()
        {
            return Some(b);
        }
        conn.query_row(
            "SELECT * FROM books WHERE id = ?1 LIMIT 1",
            params![book_id],
            |r| Self::map_book_row(&conn, r),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn get_books_libraries_map(&self) -> HashMap<String, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare("SELECT id, library_id FROM books") {
            Ok(s) => s,
            Err(_) => return HashMap::new(),
        };
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    pub fn invalidate_catalog(&self, library_id: Option<&str>) {
        let conn = self.conn.lock().unwrap();
        if let Some(lid) = library_id {
            let _ = conn.execute("DELETE FROM folders WHERE library_id = ?1", params![lid]);
            let _ = conn.execute("DELETE FROM books WHERE library_id = ?1", params![lid]);
        } else {
            let _ = conn.execute("DELETE FROM folders", []);
            let _ = conn.execute("DELETE FROM books", []);
        }
    }

    // ----------------- EPUB Metadata Cache -----------------

    pub fn get_epub_metadata(&self, cache_key: &str) -> Option<EpubMetadata> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT title, author, description, publisher, published_date, spine_count FROM epub_metadata WHERE cache_key = ?1",
            params![cache_key],
            |r| {
                Ok(EpubMetadata {
                    title: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    author: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    description: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    publisher: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    published_date: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    spine_count: r.get::<_, i64>(5).unwrap_or(0),
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn set_epub_metadata(&self, cache_key: &str, meta: &EpubMetadata) {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO epub_metadata (cache_key, title, author, description, publisher, published_date, spine_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                cache_key,
                meta.title,
                meta.author,
                meta.description,
                meta.publisher,
                meta.published_date,
                meta.spine_count
            ],
        );
    }

    // ----------------- Users -----------------

    pub fn get_users(&self) -> Vec<UserRow> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT slug, display_name, created_at, last_active_at FROM users ORDER BY last_active_at DESC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map([], |r| {
            Ok(UserRow {
                slug: r.get(0)?,
                display_name: r.get(1)?,
                created_at: r.get(2)?,
                last_active_at: r.get(3)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn touch_user(&self, slug: &str, display_name: &str) -> UserRow {
        let now = now_local_iso();
        let conn = self.conn.lock().unwrap();
        let created_at = conn
            .query_row(
                "SELECT created_at FROM users WHERE slug = ?1",
                params![slug],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or_else(|| now.clone());

        let _ = conn.execute(
            "INSERT OR REPLACE INTO users (slug, display_name, created_at, last_active_at) VALUES (?1, ?2, ?3, ?4)",
            params![slug, display_name, created_at, now],
        );
        UserRow {
            slug: slug.to_string(),
            display_name: display_name.to_string(),
            created_at,
            last_active_at: now,
        }
    }

    pub fn ensure_user(&self, username: &str) -> String {
        let (slug, display) = normalize_username(Some(username));
        let conn = self.conn.lock().unwrap();
        let exists: bool = conn
            .query_row("SELECT 1 FROM users WHERE slug = ?1", params![slug], |_| Ok(true))
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if !exists {
            let now = now_local_iso();
            let _ = conn.execute(
                "INSERT OR IGNORE INTO users (slug, display_name, created_at, last_active_at) VALUES (?1, ?2, ?3, ?4)",
                params![slug, display, now, now],
            );
        }
        slug
    }

    pub fn delete_user(&self, slug: &str) -> bool {
        if slug.is_empty() || matches!(slug, "." | ".." | "users") {
            return false;
        }
        let conn = self.conn.lock().unwrap();
        let deleted = conn
            .execute("DELETE FROM users WHERE slug = ?1", params![slug])
            .unwrap_or(0);
        let _ = conn.execute("DELETE FROM reading_progress WHERE user_slug = ?1", params![slug]);
        let _ = conn.execute("DELETE FROM favorites WHERE user_slug = ?1", params![slug]);
        let _ = conn.execute("DELETE FROM tags WHERE user_slug = ?1", params![slug]);
        let _ = conn.execute("DELETE FROM book_tags WHERE user_slug = ?1", params![slug]);
        let _ = conn.execute("DELETE FROM annotations WHERE user_slug = ?1", params![slug]);
        deleted > 0
    }

    // ----------------- Reading Progress -----------------

    fn map_progress_row(r: &rusqlite::Row<'_>, include_book_id: bool) -> rusqlite::Result<ReadingProgress> {
        let inv: i64 = r.get("invert_colors").unwrap_or(0);
        Ok(ReadingProgress {
            book_id: if include_book_id {
                r.get::<_, String>("book_id").ok()
            } else {
                None
            },
            page: r.get("page").unwrap_or(1),
            total_pages: r.get("total_pages").unwrap_or(1),
            percent: r.get("percent").unwrap_or(0.0),
            zoom: r.get("zoom").unwrap_or(1.2),
            invert_colors: inv != 0,
            status: r.get("status").unwrap_or_else(|_| "not_started".into()),
            cfi: r.get::<_, Option<String>>("cfi")?,
            updated_at: r.get::<_, Option<String>>("updated_at")?,
        })
    }

    pub fn get_progress(&self, user_slug: &str, book_id: &str) -> Option<ReadingProgress> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM reading_progress WHERE user_slug = ?1 AND book_id = ?2",
            params![user_slug, book_id],
            |r| Self::map_progress_row(r, true),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn get_all_progress(&self, user_slug: &str) -> HashMap<String, ReadingProgress> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare("SELECT * FROM reading_progress WHERE user_slug = ?1") {
            Ok(s) => s,
            Err(_) => return HashMap::new(),
        };
        let mut map = HashMap::new();
        if let Ok(rows) = stmt.query_map(params![user_slug], |r| {
            let bid: String = r.get("book_id")?;
            let prog = Self::map_progress_row(r, false)?;
            Ok((bid, prog))
        }) {
            for item in rows.flatten() {
                map.insert(item.0, item.1);
            }
        }
        map
    }

    pub fn set_progress_record(
        &self,
        user_slug: &str,
        book_id: &str,
        record: &ReadingProgress,
    ) -> ReadingProgress {
        let mut rec = record.clone();
        let updated_at = rec.updated_at.clone().unwrap_or_else(now_local_iso);
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO reading_progress
             (user_slug, book_id, page, total_pages, percent, zoom, invert_colors, status, cfi, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                user_slug,
                book_id,
                rec.page,
                rec.total_pages,
                rec.percent,
                rec.zoom,
                if rec.invert_colors { 1 } else { 0 },
                rec.status,
                rec.cfi,
                updated_at
            ],
        );
        rec.book_id = None;
        rec
    }

    pub fn save_progress(
        &self,
        user_slug: &str,
        book_id: &str,
        page: i64,
        total_pages: i64,
        zoom: Option<f64>,
        invert_colors: Option<bool>,
        cfi: Option<&str>,
        percent: Option<f64>,
    ) -> ReadingProgress {
        let existing = self.get_progress(user_slug, book_id).unwrap_or_default();
        let current_zoom = zoom
            .map(|z| (z * 100.0).round() / 100.0)
            .unwrap_or(existing.zoom);
        let current_invert = invert_colors.unwrap_or(existing.invert_colors);
        let current_cfi = cfi.map(String::from).or(existing.cfi.clone());

        let pct = if let Some(p) = percent
            && p > 0.0
        {
            (p.clamp(0.0, 100.0) * 10.0).round() / 10.0
        } else if percent == Some(0.0)
            && current_cfi.as_deref().map(|s| s.trim().is_empty()).unwrap_or(true)
        {
            0.0
        } else if current_cfi.is_some()
            && existing.percent > 0.0
            && (percent.is_none() || percent == Some(0.0))
        {
            existing.percent
        } else if total_pages > 0 && page > 0 {
            (((page as f64) / (total_pages.max(1) as f64) * 100.0) * 10.0).round() / 10.0
        } else if let Some(p) = percent {
            (p.clamp(0.0, 100.0) * 10.0).round() / 10.0
        } else {
            (((page as f64) / (total_pages.max(1) as f64) * 100.0) * 10.0).round() / 10.0
        };

        let is_in_progress = page > 1
            || pct > 0.5
            || current_cfi.as_deref().map(|s| !s.is_empty()).unwrap_or(false);

        let record = if !is_in_progress {
            ReadingProgress {
                book_id: None,
                page: 1,
                total_pages,
                percent: 0.0,
                zoom: current_zoom,
                invert_colors: current_invert,
                status: "not_started".to_string(),
                cfi: current_cfi.filter(|s| !s.is_empty()),
                updated_at: None,
            }
        } else {
            ReadingProgress {
                book_id: None,
                page: page.max(1),
                total_pages: total_pages.max(1),
                percent: pct,
                zoom: current_zoom,
                invert_colors: current_invert,
                status: "in_progress".to_string(),
                cfi: current_cfi.filter(|s| !s.is_empty()),
                updated_at: Some(now_local_iso()),
            }
        };
        self.set_progress_record(user_slug, book_id, &record)
    }

    pub fn set_zoom(&self, user_slug: &str, book_id: &str, zoom: f64) -> ReadingProgress {
        let mut existing = self.get_progress(user_slug, book_id).unwrap_or_default();
        existing.zoom = (zoom * 100.0).round() / 100.0;
        self.set_progress_record(user_slug, book_id, &existing)
    }

    pub fn set_night_mode(
        &self,
        user_slug: &str,
        book_id: &str,
        invert_colors: bool,
    ) -> ReadingProgress {
        let mut existing = self.get_progress(user_slug, book_id).unwrap_or_default();
        existing.invert_colors = invert_colors;
        self.set_progress_record(user_slug, book_id, &existing)
    }

    pub fn reset_progress(&self, user_slug: &str, book_id: &str) -> ReadingProgress {
        let existing = self.get_progress(user_slug, book_id).unwrap_or_default();
        let rec = ReadingProgress {
            book_id: None,
            page: 1,
            total_pages: existing.total_pages,
            percent: 0.0,
            zoom: existing.zoom,
            invert_colors: existing.invert_colors,
            status: "not_started".to_string(),
            cfi: None,
            updated_at: None,
        };
        self.set_progress_record(user_slug, book_id, &rec)
    }

    pub fn update_percent(&self, user_slug: &str, book_id: &str, percent: f64) {
        if let Some(mut existing) = self.get_progress(user_slug, book_id) {
            existing.percent = (percent.clamp(0.0, 100.0) * 10.0).round() / 10.0;
            self.set_progress_record(user_slug, book_id, &existing);
        }
    }

    pub fn mark_completed(&self, user_slug: &str, book_id: &str, total_pages: i64) -> ReadingProgress {
        let existing = self.get_progress(user_slug, book_id).unwrap_or_default();
        let rec = ReadingProgress {
            book_id: None,
            page: total_pages,
            total_pages,
            percent: 100.0,
            zoom: existing.zoom,
            invert_colors: existing.invert_colors,
            status: "completed".to_string(),
            cfi: None,
            updated_at: Some(now_local_iso()),
        };
        self.set_progress_record(user_slug, book_id, &rec)
    }

    pub fn get_recent_progress(
        &self,
        user_slug: &str,
        limit: i64,
        include_completed: bool,
    ) -> Vec<ReadingProgress> {
        let conn = self.conn.lock().unwrap();
        let sql = if include_completed {
            "SELECT * FROM reading_progress WHERE user_slug = ?1 AND (page > 1 OR percent > 0.5 OR cfi IS NOT NULL) ORDER BY updated_at DESC LIMIT ?2"
        } else {
            "SELECT * FROM reading_progress WHERE user_slug = ?1 AND (page > 1 OR percent > 0.5 OR cfi IS NOT NULL) AND percent < 100.0 ORDER BY updated_at DESC LIMIT ?2"
        };
        let mut stmt = match conn.prepare(sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![user_slug, limit], |r| Self::map_progress_row(r, true))
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    pub fn get_completed_progress(&self, user_slug: &str, limit: i64) -> Vec<ReadingProgress> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT * FROM reading_progress WHERE user_slug = ?1 AND (status = 'completed' OR percent >= 100.0) ORDER BY updated_at DESC LIMIT ?2",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![user_slug, limit], |r| Self::map_progress_row(r, true))
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    // ----------------- Favorites -----------------

    pub fn is_favorite(&self, user_slug: &str, book_id: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT 1 FROM favorites WHERE user_slug = ?1 AND book_id = ?2",
            params![user_slug, book_id],
            |_| Ok(true),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or(false)
    }

    pub fn get_favorite_ids(&self, user_slug: &str) -> Vec<String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT book_id FROM favorites WHERE user_slug = ?1 ORDER BY created_at DESC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![user_slug], |r| r.get::<_, String>(0))
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    pub fn toggle_favorite(&self, user_slug: &str, book_id: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM favorites WHERE user_slug = ?1 AND book_id = ?2",
                params![user_slug, book_id],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if exists {
            let _ = conn.execute(
                "DELETE FROM favorites WHERE user_slug = ?1 AND book_id = ?2",
                params![user_slug, book_id],
            );
            false
        } else {
            let _ = conn.execute(
                "INSERT INTO favorites (user_slug, book_id, created_at) VALUES (?1, ?2, ?3)",
                params![user_slug, book_id, now_local_iso()],
            );
            true
        }
    }

    // ----------------- Tags -----------------

    pub fn get_tags(
        &self,
        user_slug: &str,
        library_id: Option<&str>,
        book_ids_in_scope: Option<&HashSet<String>>,
    ) -> Vec<Tag> {
        let conn = self.conn.lock().unwrap();
        let sql = if library_id.is_some() {
            "SELECT id, name, color, library_id, created_at FROM tags WHERE user_slug = ?1 AND library_id = ?2 ORDER BY name COLLATE NOCASE ASC"
        } else {
            "SELECT id, name, color, library_id, created_at FROM tags WHERE user_slug = ?1 ORDER BY name COLLATE NOCASE ASC"
        };
        let mut stmt = match conn.prepare(sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows: Vec<Tag> = if let Some(lid) = library_id {
            stmt.query_map(params![user_slug, lid], |r| {
                Ok(Tag {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    color: r.get(2)?,
                    library_id: r.get(3)?,
                    created_at: r.get(4)?,
                    book_count: Some(0),
                })
            })
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
        } else {
            stmt.query_map(params![user_slug], |r| {
                Ok(Tag {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    color: r.get(2)?,
                    library_id: r.get(3)?,
                    created_at: r.get(4)?,
                    book_count: Some(0),
                })
            })
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
        };

        rows.into_iter()
            .map(|mut tag| {
                let count: i64 = if let Some(scope) = book_ids_in_scope {
                    let mut cstmt = conn
                        .prepare("SELECT book_id FROM book_tags WHERE user_slug = ?1 AND tag_id = ?2")
                        .unwrap();
                    cstmt
                        .query_map(params![user_slug, tag.id], |r| r.get::<_, String>(0))
                        .map(|it| it.flatten().filter(|bid| scope.contains(bid)).count() as i64)
                        .unwrap_or(0)
                } else {
                    conn.query_row(
                        "SELECT count(*) FROM book_tags WHERE user_slug = ?1 AND tag_id = ?2",
                        params![user_slug, tag.id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0)
                };
                tag.book_count = Some(count);
                tag
            })
            .collect()
    }

    pub fn get_tag(&self, user_slug: &str, tag_id: &str) -> Option<Tag> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, name, color, library_id, created_at FROM tags WHERE user_slug = ?1 AND id = ?2",
            params![user_slug, tag_id],
            |r| {
                Ok(Tag {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    color: r.get(2)?,
                    library_id: r.get(3)?,
                    created_at: r.get(4)?,
                    book_count: None,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn create_tag(
        &self,
        user_slug: &str,
        name: &str,
        color: &str,
        library_id: Option<&str>,
    ) -> Result<Tag, String> {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            return Err("Tag name cannot be empty".to_string());
        }
        let color_val = if VALID_TAG_COLORS.contains(&color) {
            color
        } else {
            "amber"
        };
        let lib_id = library_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default");

        let conn = self.conn.lock().unwrap();
        if let Ok(Some(mut existing)) = conn
            .query_row(
                "SELECT id, name, color, library_id, created_at FROM tags WHERE user_slug = ?1 AND library_id = ?2 AND lower(name) = lower(?3)",
                params![user_slug, lib_id, clean_name],
                |r| {
                    Ok(Tag {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        color: r.get(2)?,
                        library_id: r.get(3)?,
                        created_at: r.get(4)?,
                        book_count: Some(0),
                    })
                },
            )
            .optional()
        {
            let count: i64 = conn
                .query_row(
                    "SELECT count(*) FROM book_tags WHERE user_slug = ?1 AND tag_id = ?2",
                    params![user_slug, existing.id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            existing.book_count = Some(count);
            return Ok(existing);
        }

        let tag_id = format!("tag_{}", &Uuid::new_v4().simple().to_string()[..8]);
        let now = now_local_iso();
        let _ = conn.execute(
            "INSERT INTO tags (id, user_slug, name, color, library_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![tag_id, user_slug, clean_name, color_val, lib_id, now],
        );
        Ok(Tag {
            id: tag_id,
            name: clean_name.to_string(),
            color: color_val.to_string(),
            library_id: lib_id.to_string(),
            created_at: now,
            book_count: Some(0),
        })
    }

    pub fn update_tag(
        &self,
        user_slug: &str,
        tag_id: &str,
        name: Option<&str>,
        color: Option<&str>,
    ) -> Option<Tag> {
        let conn = self.conn.lock().unwrap();
        let cur: Tag = conn
            .query_row(
                "SELECT id, name, color, library_id, created_at FROM tags WHERE user_slug = ?1 AND id = ?2",
                params![user_slug, tag_id],
                |r| {
                    Ok(Tag {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        color: r.get(2)?,
                        library_id: r.get(3)?,
                        created_at: r.get(4)?,
                        book_count: None,
                    })
                },
            )
            .optional()
            .ok()??;

        let new_name = name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cur.name)
            .to_string();
        let new_color = color
            .filter(|s| !s.is_empty())
            .unwrap_or(&cur.color)
            .to_string();

        let _ = conn.execute(
            "UPDATE tags SET name = ?1, color = ?2 WHERE user_slug = ?3 AND id = ?4",
            params![new_name, new_color, user_slug, tag_id],
        );
        let count: i64 = conn
            .query_row(
                "SELECT count(*) FROM book_tags WHERE user_slug = ?1 AND tag_id = ?2",
                params![user_slug, tag_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        Some(Tag {
            id: cur.id,
            name: new_name,
            color: new_color,
            library_id: cur.library_id,
            created_at: cur.created_at,
            book_count: Some(count),
        })
    }

    pub fn delete_tag(&self, user_slug: &str, tag_id: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        let res = conn
            .execute(
                "DELETE FROM tags WHERE user_slug = ?1 AND id = ?2",
                params![user_slug, tag_id],
            )
            .unwrap_or(0);
        let _ = conn.execute(
            "DELETE FROM book_tags WHERE user_slug = ?1 AND tag_id = ?2",
            params![user_slug, tag_id],
        );
        res > 0
    }

    pub fn get_book_tags(&self, user_slug: &str, book_id: &str) -> Vec<Tag> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT t.id, t.name, t.color, t.library_id, t.created_at
             FROM tags t
             JOIN book_tags bt ON t.id = bt.tag_id AND t.user_slug = bt.user_slug
             WHERE bt.user_slug = ?1 AND bt.book_id = ?2
             ORDER BY t.name COLLATE NOCASE ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![user_slug, book_id], |r| {
            Ok(Tag {
                id: r.get(0)?,
                name: r.get(1)?,
                color: r.get(2)?,
                library_id: r.get(3)?,
                created_at: r.get(4)?,
                book_count: None,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// Bulk fetch all book->tags mapping for a user (eliminates N+1 queries in `/api/books`!).
    pub fn get_all_book_tags_map(&self, user_slug: &str) -> HashMap<String, Vec<Tag>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT bt.book_id, t.id, t.name, t.color, t.library_id, t.created_at
             FROM tags t
             JOIN book_tags bt ON t.id = bt.tag_id AND t.user_slug = bt.user_slug
             WHERE bt.user_slug = ?1
             ORDER BY t.name COLLATE NOCASE ASC",
        ) {
            Ok(s) => s,
            Err(_) => return HashMap::new(),
        };
        let mut map: HashMap<String, Vec<Tag>> = HashMap::new();
        if let Ok(rows) = stmt.query_map(params![user_slug], |r| {
            let bid: String = r.get(0)?;
            let tag = Tag {
                id: r.get(1)?,
                name: r.get(2)?,
                color: r.get(3)?,
                library_id: r.get(4)?,
                created_at: r.get(5)?,
                book_count: None,
            };
            Ok((bid, tag))
        }) {
            for (bid, tag) in rows.flatten() {
                map.entry(bid).or_default().push(tag);
            }
        }
        map
    }

    pub fn set_book_tags(&self, user_slug: &str, book_id: &str, tag_ids: &[String]) -> Vec<Tag> {
        {
            let conn = self.conn.lock().unwrap();
            let _ = conn.execute(
                "DELETE FROM book_tags WHERE user_slug = ?1 AND book_id = ?2",
                params![user_slug, book_id],
            );
            for tid in tag_ids {
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO book_tags (user_slug, book_id, tag_id)
                     SELECT ?1, ?2, id FROM tags WHERE user_slug = ?1 AND id = ?3",
                    params![user_slug, book_id, tid],
                );
            }
        }
        self.get_book_tags(user_slug, book_id)
    }

    pub fn toggle_book_tag(&self, user_slug: &str, book_id: &str, tag_id: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        let tag_ok: bool = conn
            .query_row(
                "SELECT 1 FROM tags WHERE user_slug = ?1 AND id = ?2",
                params![user_slug, tag_id],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if !tag_ok {
            return false;
        }
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM book_tags WHERE user_slug = ?1 AND book_id = ?2 AND tag_id = ?3",
                params![user_slug, book_id, tag_id],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if exists {
            let _ = conn.execute(
                "DELETE FROM book_tags WHERE user_slug = ?1 AND book_id = ?2 AND tag_id = ?3",
                params![user_slug, book_id, tag_id],
            );
            false
        } else {
            let _ = conn.execute(
                "INSERT INTO book_tags (user_slug, book_id, tag_id) VALUES (?1, ?2, ?3)",
                params![user_slug, book_id, tag_id],
            );
            true
        }
    }

    pub fn get_book_ids_for_tag(&self, user_slug: &str, tag_id: &str) -> Vec<String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT book_id FROM book_tags WHERE user_slug = ?1 AND tag_id = ?2",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![user_slug, tag_id], |r| r.get::<_, String>(0))
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    // ----------------- Annotations -----------------

    pub fn get_annotations(&self, user_slug: &str, book_id: &str) -> Vec<Annotation> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT id, book_id, page, cfi, chapter, text, color, comment, rects, created_at, updated_at
             FROM annotations WHERE user_slug = ?1 AND book_id = ?2 ORDER BY page ASC, created_at ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![user_slug, book_id], |r| {
            let rects_str: String = r.get::<_, Option<String>>(8)?.unwrap_or_else(|| "[]".into());
            let rects: Vec<Value> = serde_json::from_str(&rects_str).unwrap_or_default();
            Ok(Annotation {
                id: r.get(0)?,
                book_id: r.get(1)?,
                page: r.get(2)?,
                cfi: r.get(3)?,
                chapter: r.get(4)?,
                text: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                color: r.get::<_, Option<String>>(6)?.unwrap_or_else(|| "yellow".into()),
                comment: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                rects,
                created_at: r.get(9)?,
                updated_at: r.get(10)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn add_annotation(
        &self,
        user_slug: &str,
        book_id: &str,
        page: i64,
        cfi: Option<&str>,
        chapter: Option<&str>,
        text: &str,
        color: &str,
        comment: &str,
        rects: Vec<Value>,
    ) -> Annotation {
        let ann_id = format!("ann_{}", &Uuid::new_v4().simple().to_string()[..12]);
        let now = now_local_iso();
        let raw_text = text.trim().to_string();
        let safe_cfi = sanitize_cfi_range(cfi, Some(&raw_text));
        let clean_comment = comment.trim().to_string();
        let rects_json = serde_json::to_string(&rects).unwrap_or_else(|_| "[]".into());

        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO annotations (id, user_slug, book_id, page, cfi, chapter, text, color, comment, rects, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                ann_id,
                user_slug,
                book_id,
                page,
                safe_cfi,
                chapter,
                raw_text,
                color,
                clean_comment,
                rects_json,
                now,
                now
            ],
        );

        Annotation {
            id: ann_id,
            book_id: book_id.to_string(),
            page,
            cfi: safe_cfi,
            chapter: chapter.map(String::from),
            text: raw_text,
            color: color.to_string(),
            comment: clean_comment,
            rects,
            created_at: now.clone(),
            updated_at: now,
        }
    }

    pub fn update_annotation(
        &self,
        user_slug: &str,
        book_id: &str,
        annotation_id: &str,
        comment: Option<&str>,
        color: Option<&str>,
    ) -> Option<Annotation> {
        let conn = self.conn.lock().unwrap();
        let mut item: Annotation = conn
            .query_row(
                "SELECT id, book_id, page, cfi, chapter, text, color, comment, rects, created_at, updated_at
                 FROM annotations WHERE user_slug = ?1 AND book_id = ?2 AND id = ?3",
                params![user_slug, book_id, annotation_id],
                |r| {
                    let rects_str: String =
                        r.get::<_, Option<String>>(8)?.unwrap_or_else(|| "[]".into());
                    Ok(Annotation {
                        id: r.get(0)?,
                        book_id: r.get(1)?,
                        page: r.get(2)?,
                        cfi: r.get(3)?,
                        chapter: r.get(4)?,
                        text: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                        color: r.get::<_, Option<String>>(6)?.unwrap_or_else(|| "yellow".into()),
                        comment: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                        rects: serde_json::from_str(&rects_str).unwrap_or_default(),
                        created_at: r.get(9)?,
                        updated_at: r.get(10)?,
                    })
                },
            )
            .optional()
            .ok()??;

        if let Some(c) = comment {
            item.comment = c.trim().to_string();
        }
        if let Some(col) = color {
            item.color = col.to_string();
        }
        item.updated_at = now_local_iso();

        let _ = conn.execute(
            "UPDATE annotations SET comment = ?1, color = ?2, updated_at = ?3 WHERE user_slug = ?4 AND id = ?5",
            params![item.comment, item.color, item.updated_at, user_slug, annotation_id],
        );
        Some(item)
    }

    pub fn delete_annotation(&self, user_slug: &str, book_id: &str, annotation_id: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM annotations WHERE user_slug = ?1 AND book_id = ?2 AND id = ?3",
            params![user_slug, book_id, annotation_id],
        )
        .unwrap_or(0)
            > 0
    }

    // ----------------- Lookups -----------------

    pub fn get_lookup(&self, lookup_type: &str, key: &str) -> Option<Value> {
        let conn = self.conn.lock().unwrap();
        let raw: String = conn
            .query_row(
                "SELECT payload FROM lookups WHERE lookup_type = ?1 AND lookup_key = ?2",
                params![lookup_type, key],
                |r| r.get(0),
            )
            .optional()
            .ok()??;
        serde_json::from_str(&raw).ok()
    }

    pub fn set_lookup(&self, lookup_type: &str, key: &str, payload: &Value) {
        let conn = self.conn.lock().unwrap();
        if let Ok(serialized) = serde_json::to_string(payload) {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO lookups (lookup_type, lookup_key, payload) VALUES (?1, ?2, ?3)",
                params![lookup_type, key, serialized],
            );
        }
    }

    // ----------------- AI Conversations & Messages -----------------

    pub fn list_ai_conversations(&self, user_slug: &str, book_id: &str) -> Vec<AiConversation> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT c.id, c.user_slug, c.book_id, c.title, c.agy_conversation_id, c.created_at, c.updated_at,
                    COUNT(m.id) as message_count,
                    (SELECT content FROM ai_messages WHERE conversation_id = c.id ORDER BY created_at DESC LIMIT 1) as last_message
             FROM ai_conversations c
             LEFT JOIN ai_messages m ON m.conversation_id = c.id
             WHERE c.user_slug = ?1 AND c.book_id = ?2
             GROUP BY c.id
             ORDER BY c.updated_at DESC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![user_slug, book_id], |r| {
            Ok(AiConversation {
                id: r.get(0)?,
                user_slug: r.get(1)?,
                book_id: r.get(2)?,
                title: r.get(3)?,
                agy_conversation_id: r.get(4)?,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
                message_count: Some(r.get(7)?),
                last_message: r.get(8)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn get_ai_conversation(&self, user_slug: &str, conversation_id: &str) -> Option<AiConversation> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, user_slug, book_id, title, agy_conversation_id, created_at, updated_at
             FROM ai_conversations WHERE user_slug = ?1 AND id = ?2",
            params![user_slug, conversation_id],
            |r| {
                Ok(AiConversation {
                    id: r.get(0)?,
                    user_slug: r.get(1)?,
                    book_id: r.get(2)?,
                    title: r.get(3)?,
                    agy_conversation_id: r.get(4)?,
                    created_at: r.get(5)?,
                    updated_at: r.get(6)?,
                    message_count: None,
                    last_message: None,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn get_ai_messages(&self, conversation_id: &str) -> Vec<AiMessage> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT id, conversation_id, role, content, location, created_at
             FROM ai_messages WHERE conversation_id = ?1 ORDER BY created_at ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![conversation_id], |r| {
            Ok(AiMessage {
                id: r.get(0)?,
                conversation_id: r.get(1)?,
                role: r.get(2)?,
                content: r.get(3)?,
                location: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                created_at: r.get(5)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn create_ai_conversation(
        &self,
        user_slug: &str,
        book_id: &str,
        title: &str,
        conversation_id: Option<&str>,
    ) -> AiConversation {
        let cid = conversation_id
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        let now = now_local_iso();
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO ai_conversations (id, user_slug, book_id, title, agy_conversation_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)",
            params![cid, user_slug, book_id, title, now, now],
        );
        AiConversation {
            id: cid,
            user_slug: user_slug.to_string(),
            book_id: book_id.to_string(),
            title: title.to_string(),
            agy_conversation_id: None,
            created_at: now.clone(),
            updated_at: now,
            message_count: Some(0),
            last_message: None,
        }
    }

    pub fn update_ai_conversation(
        &self,
        user_slug: &str,
        conversation_id: &str,
        title: &str,
    ) -> Option<AiConversation> {
        let now = now_local_iso();
        let conn = self.conn.lock().unwrap();
        let mut cur: AiConversation = conn
            .query_row(
                "SELECT id, user_slug, book_id, title, agy_conversation_id, created_at, updated_at
                 FROM ai_conversations WHERE user_slug = ?1 AND id = ?2",
                params![user_slug, conversation_id],
                |r| {
                    Ok(AiConversation {
                        id: r.get(0)?,
                        user_slug: r.get(1)?,
                        book_id: r.get(2)?,
                        title: r.get(3)?,
                        agy_conversation_id: r.get(4)?,
                        created_at: r.get(5)?,
                        updated_at: r.get(6)?,
                        message_count: None,
                        last_message: None,
                    })
                },
            )
            .optional()
            .ok()??;

        let _ = conn.execute(
            "UPDATE ai_conversations SET title = ?1, updated_at = ?2 WHERE user_slug = ?3 AND id = ?4",
            params![title, now, user_slug, conversation_id],
        );
        cur.title = title.to_string();
        cur.updated_at = now;
        Some(cur)
    }

    pub fn delete_ai_conversation(&self, user_slug: &str, conversation_id: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM ai_conversations WHERE user_slug = ?1 AND id = ?2",
                params![user_slug, conversation_id],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if !exists {
            return false;
        }
        let _ = conn.execute(
            "DELETE FROM ai_messages WHERE conversation_id = ?1",
            params![conversation_id],
        );
        let _ = conn.execute(
            "DELETE FROM ai_conversations WHERE user_slug = ?1 AND id = ?2",
            params![user_slug, conversation_id],
        );
        true
    }

    pub fn add_ai_message(
        &self,
        conversation_id: &str,
        role: &str,
        content: &str,
        location: Option<&str>,
    ) -> AiMessage {
        let mid = Uuid::new_v4().simple().to_string();
        let now = now_local_iso();
        let loc = location.unwrap_or("");
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO ai_messages (id, conversation_id, role, content, location, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![mid, conversation_id, role, content, loc, now],
        );
        let _ = conn.execute(
            "UPDATE ai_conversations SET updated_at = ?1 WHERE id = ?2",
            params![now, conversation_id],
        );
        AiMessage {
            id: mid,
            conversation_id: conversation_id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            location: loc.to_string(),
            created_at: now,
        }
    }

    // ----------------- Daily Reading Activity & Streaks -----------------

    pub fn record_reading_activity(
        &self,
        user_slug: &str,
        date_str: &str,
        book_id: &str,
        pages: &[i64],
        reading_time_seconds: i64,
    ) -> Value {
        let now_iso = now_utc_iso();
        let conn = self.conn.lock().unwrap();
        let existing: Option<(String, i64)> = conn
            .query_row(
                "SELECT pages_json, reading_time_seconds FROM daily_reading_activity WHERE user_slug = ?1 AND date = ?2 AND book_id = ?3",
                params![user_slug, date_str, book_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();

        let (merged_pages, total_seconds) = if let Some((pages_json, existing_secs)) = existing {
            let mut set: BTreeSet<i64> = serde_json::from_str::<Vec<i64>>(&pages_json)
                .unwrap_or_default()
                .into_iter()
                .collect();
            for &p in pages {
                set.insert(p);
            }
            let merged: Vec<i64> = set.into_iter().collect();
            let secs = existing_secs + reading_time_seconds.max(0);
            let merged_json = serde_json::to_string(&merged).unwrap_or_else(|_| "[]".into());
            let _ = conn.execute(
                "UPDATE daily_reading_activity
                 SET pages_read = ?1, reading_time_seconds = ?2, pages_json = ?3, updated_at = ?4
                 WHERE user_slug = ?5 AND date = ?6 AND book_id = ?7",
                params![merged.len() as i64, secs, merged_json, now_iso, user_slug, date_str, book_id],
            );
            (merged, secs)
        } else {
            let set: BTreeSet<i64> = pages.iter().copied().collect();
            let merged: Vec<i64> = set.into_iter().collect();
            let secs = reading_time_seconds.max(0);
            let merged_json = serde_json::to_string(&merged).unwrap_or_else(|_| "[]".into());
            let _ = conn.execute(
                "INSERT INTO daily_reading_activity
                 (user_slug, date, book_id, pages_read, reading_time_seconds, pages_json, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![user_slug, date_str, book_id, merged.len() as i64, secs, merged_json, now_iso],
            );
            (merged, secs)
        };

        json!({
            "user_slug": user_slug,
            "date": date_str,
            "book_id": book_id,
            "pages_read": merged_pages.len(),
            "reading_time_seconds": total_seconds,
            "pages": merged_pages,
        })
    }

    pub fn get_daily_goal(&self, user_slug: &str) -> i64 {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT daily_pages_goal FROM user_goals WHERE user_slug = ?1",
            params![user_slug],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .ok()
        .flatten()
        .map(|g| g.max(1))
        .unwrap_or(10)
    }

    pub fn set_daily_goal(&self, user_slug: &str, goal: i64) -> i64 {
        let clean = goal.clamp(1, 1000);
        let now_iso = now_utc_iso();
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO user_goals (user_slug, daily_pages_goal, updated_at) VALUES (?1, ?2, ?3)",
            params![user_slug, clean, now_iso],
        );
        clean
    }

    pub fn get_reading_activity_history(&self, user_slug: &str, days: i64) -> Vec<Value> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT date,
                    SUM(pages_read) as total_pages,
                    SUM(reading_time_seconds) as total_seconds,
                    COUNT(DISTINCT book_id) as books_count
             FROM daily_reading_activity
             WHERE user_slug = ?1 AND date >= date('now', '-' || ?2 || ' days')
             GROUP BY date
             ORDER BY date ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![user_slug, days], |r| {
            Ok(json!({
                "date": r.get::<_, String>(0)?,
                "total_pages": r.get::<_, i64>(1).unwrap_or(0),
                "total_seconds": r.get::<_, i64>(2).unwrap_or(0),
                "books_count": r.get::<_, i64>(3).unwrap_or(0),
            }))
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn get_activity_details_for_date(&self, user_slug: &str, date_str: &str) -> Vec<Value> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn.prepare(
            "SELECT a.book_id,
                    a.pages_read,
                    a.reading_time_seconds,
                    a.pages_json,
                    COALESCE(b.title, a.book_id) as title,
                    COALESCE(b.author, '') as author,
                    COALESCE(b.format, '') as format,
                    COALESCE(b.library_id, '') as library_id,
                    COALESCE(b.path, '') as path,
                    COALESCE(b.filename, '') as filename
             FROM daily_reading_activity a
             LEFT JOIN books b ON b.id = a.book_id
             WHERE a.user_slug = ?1 AND a.date = ?2
             ORDER BY a.pages_read DESC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![user_slug, date_str], |r| {
            let book_id: String = r.get(0)?;
            let pages_json: String = r.get::<_, Option<String>>(3)?.unwrap_or_else(|| "[]".into());
            let pages: Vec<i64> = serde_json::from_str(&pages_json).unwrap_or_default();
            Ok(json!({
                "book_id": book_id,
                "id": book_id,
                "pages_read": r.get::<_, i64>(1).unwrap_or(0),
                "reading_time_seconds": r.get::<_, i64>(2).unwrap_or(0),
                "pages_json": pages_json,
                "pages": pages,
                "title": r.get::<_, String>(4).unwrap_or_default(),
                "author": r.get::<_, String>(5).unwrap_or_default(),
                "format": r.get::<_, String>(6).unwrap_or_default(),
                "library_id": r.get::<_, String>(7).unwrap_or_default(),
                "path": r.get::<_, String>(8).unwrap_or_default(),
                "filename": r.get::<_, String>(9).unwrap_or_default(),
                "cover_url": format!("/api/cover/{book_id}"),
            }))
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn get_reading_stats(&self, user_slug: &str, today_str: Option<&str>) -> Value {
        let today = today_str
            .map(String::from)
            .unwrap_or_else(|| Utc::now().format("%Y-%m-%d").to_string());

        let conn = self.conn.lock().unwrap();
        let (total_pages, total_seconds, total_days): (i64, i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM(pages_read), 0), COALESCE(SUM(reading_time_seconds), 0), COUNT(DISTINCT date)
                 FROM daily_reading_activity WHERE user_slug = ?1",
                params![user_slug],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap_or((0, 0, 0));

        let pages_today: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(pages_read), 0) FROM daily_reading_activity WHERE user_slug = ?1 AND date = ?2",
                params![user_slug, today],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let goal: i64 = conn
            .query_row(
                "SELECT daily_pages_goal FROM user_goals WHERE user_slug = ?1",
                params![user_slug],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .ok()
            .flatten()
            .map(|g| g.max(1))
            .unwrap_or(10);

        let mut active_dates: HashSet<String> = HashSet::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT date, SUM(pages_read) as pages FROM daily_reading_activity WHERE user_slug = ?1 GROUP BY date HAVING pages > 0 ORDER BY date DESC",
        ) && let Ok(rows) = stmt.query_map(params![user_slug], |r| r.get::<_, String>(0))
        {
            for d in rows.flatten() {
                active_dates.insert(d);
            }
        }

        let today_date = NaiveDate::parse_from_str(&today, "%Y-%m-%d")
            .unwrap_or_else(|_| Utc::now().date_naive());

        let mut current_streak: i64 = 0;
        let mut check_date = if active_dates.contains(&today) {
            today_date
        } else {
            today_date - Duration::days(1)
        };
        while active_dates.contains(&check_date.format("%Y-%m-%d").to_string()) {
            current_streak += 1;
            check_date -= Duration::days(1);
        }

        let mut parsed_dates: Vec<NaiveDate> = active_dates
            .iter()
            .filter_map(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            .collect();
        parsed_dates.sort();

        let mut best_streak: i64 = 0;
        let mut temp_streak: i64 = 0;
        let mut prev_d: Option<NaiveDate> = None;
        for d in parsed_dates {
            if prev_d.map(|p| (d - p).num_days() == 1).unwrap_or(true) {
                temp_streak += 1;
            } else {
                temp_streak = 1;
            }
            if temp_streak > best_streak {
                best_streak = temp_streak;
            }
            prev_d = Some(d);
        }

        let mut completed_books: Vec<Value> = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT rp.book_id,
                    rp.updated_at as completed_at,
                    COALESCE(b.title, rp.book_id) as title,
                    COALESCE(b.author, '') as author,
                    COALESCE(b.format, '') as format,
                    COALESCE(b.library_id, '') as library_id,
                    COALESCE(b.path, '') as path,
                    COALESCE(b.filename, '') as filename
             FROM reading_progress rp
             LEFT JOIN books b ON b.id = rp.book_id
             WHERE rp.user_slug = ?1 AND (rp.status = 'completed' OR rp.percent >= 100)
             ORDER BY rp.updated_at DESC",
        ) && let Ok(rows) = stmt.query_map(params![user_slug], |r| {
            let bid: String = r.get(0)?;
            Ok(json!({
                "id": bid,
                "book_id": bid,
                "completed_at": r.get::<_, Option<String>>(1)?,
                "title": r.get::<_, String>(2).unwrap_or_default(),
                "author": r.get::<_, String>(3).unwrap_or_default(),
                "format": r.get::<_, String>(4).unwrap_or_default(),
                "library_id": r.get::<_, String>(5).unwrap_or_default(),
                "path": r.get::<_, String>(6).unwrap_or_default(),
                "filename": r.get::<_, String>(7).unwrap_or_default(),
                "cover_url": format!("/api/cover/{bid}"),
            }))
        }) {
            completed_books = rows.flatten().collect();
        }

        json!({
            "current_streak": current_streak,
            "best_streak": best_streak,
            "total_pages": total_pages,
            "total_seconds": total_seconds,
            "total_days": total_days,
            "pages_today": pages_today,
            "daily_goal": goal,
            "goal_met_today": pages_today >= goal,
            "completed_books": completed_books,
        })
    }
}
