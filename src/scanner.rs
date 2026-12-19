use crate::db::Database;
use crate::models::{Book, EpubMetadata, Folder, Library, PathValidation};
use regex::Regex;
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::UNIX_EPOCH;
use uuid::Uuid;

pub fn is_book_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".pdf") || lower.ends_with(".epub")
}

pub fn format_size(bytes_size: i64) -> String {
    let mut size = bytes_size.max(0) as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if size < 1024.0 {
            return if unit == "B" {
                format!("{bytes_size} B")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.0;
    }
    format!("{size:.1} TB")
}

pub fn clean_title(filename: &str) -> String {
    static UNDERSCORES: OnceLock<Regex> = OnceLock::new();
    static SPACES: OnceLock<Regex> = OnceLock::new();

    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename);
    let u = UNDERSCORES.get_or_init(|| Regex::new(r"_+").unwrap());
    let s = SPACES.get_or_init(|| Regex::new(r"\s+").unwrap());
    let step1 = u.replace_all(stem, " ");
    s.replace_all(&step1, " ").trim().to_string()
}

pub fn format_shelf_name(shelf_dir: &str) -> String {
    if shelf_dir == "_general" {
        "General".to_string()
    } else {
        shelf_dir.replace('-', " ").trim().to_string()
    }
}

pub fn compute_book_id(shelf: &str, filename: &str, library_id: &str) -> String {
    let raw = if library_id.is_empty() || library_id == "default" {
        format!("{shelf}:::{filename}")
    } else {
        format!("{library_id}:::{shelf}:::{filename}")
    };
    let mut hasher = Sha1::new();
    hasher.update(raw.as_bytes());
    let hex_str = hex::encode(hasher.finalize());
    hex_str[..16].to_string()
}

pub fn expand_and_normalize_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let expanded = if trimmed == "~" {
        std::env::var("HOME").unwrap_or_else(|_| "~".to_string())
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            format!("{home}/{rest}")
        } else {
            trimmed.to_string()
        }
    } else {
        trimmed.to_string()
    };

    let p = PathBuf::from(&expanded);
    if p.is_absolute() {
        p
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(p)
    } else {
        p
    }
}

pub fn validate_path(path: &str) -> PathValidation {
    let clean = path.trim();
    if clean.is_empty() {
        return PathValidation {
            valid: false,
            exists: false,
            is_dir: false,
            shelf_count: 0,
            folder_count: 0,
            book_count: 0,
            error: Some("path_empty".to_string()),
            normalized_path: String::new(),
        };
    }

    let norm = expand_and_normalize_path(clean);
    let norm_str = norm.to_string_lossy().to_string();

    if !norm.exists() {
        return PathValidation {
            valid: false,
            exists: false,
            is_dir: false,
            shelf_count: 0,
            folder_count: 0,
            book_count: 0,
            error: Some("path_not_found".to_string()),
            normalized_path: norm_str,
        };
    }

    if !norm.is_dir() {
        return PathValidation {
            valid: false,
            exists: true,
            is_dir: false,
            shelf_count: 0,
            folder_count: 0,
            book_count: 0,
            error: Some("not_a_directory".to_string()),
            normalized_path: norm_str,
        };
    }

    let read_dir = match fs::read_dir(&norm) {
        Ok(rd) => rd,
        Err(e) => {
            return PathValidation {
                valid: false,
                exists: true,
                is_dir: true,
                shelf_count: 0,
                folder_count: 0,
                book_count: 0,
                error: Some(e.to_string()),
                normalized_path: norm_str,
            };
        }
    };

    let mut entries: Vec<PathBuf> = read_dir.flatten().map(|e| e.path()).collect();
    entries.sort();

    let mut folder_count = 0usize;
    let mut book_count = 0usize;

    let root_books = entries
        .iter()
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(is_book_file)
                    .unwrap_or(false)
        })
        .count();
    if root_books > 0 {
        folder_count += 1;
        book_count += root_books;
    }

    for entry in &entries {
        if entry.is_dir()
            && let Ok(sub_rd) = fs::read_dir(entry)
        {
            let sub_books = sub_rd
                .flatten()
                .filter(|e| {
                    e.file_name()
                        .to_str()
                        .map(is_book_file)
                        .unwrap_or(false)
                })
                .count();
            if sub_books > 0 {
                folder_count += 1;
                book_count += sub_books;
            }
        }
    }

    PathValidation {
        valid: true,
        exists: true,
        is_dir: true,
        shelf_count: folder_count,
        folder_count,
        book_count,
        error: if book_count > 0 {
            None
        } else {
            Some("no_pdfs_found".to_string())
        },
        normalized_path: norm_str,
    }
}

pub fn read_epub_metadata_from_disk(epub_path: &Path) -> EpubMetadata {
    static FULL_PATH_RE: OnceLock<Regex> = OnceLock::new();
    static TITLE_RE: OnceLock<Regex> = OnceLock::new();
    static AUTHOR_RE: OnceLock<Regex> = OnceLock::new();
    static DESC_RE: OnceLock<Regex> = OnceLock::new();
    static PUB_RE: OnceLock<Regex> = OnceLock::new();
    static DATE_RE: OnceLock<Regex> = OnceLock::new();
    static SPINE_RE: OnceLock<Regex> = OnceLock::new();
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    static WS_RE: OnceLock<Regex> = OnceLock::new();

    let mut meta = EpubMetadata::default();
    let file = match fs::File::open(epub_path) {
        Ok(f) => f,
        Err(_) => return meta,
    };
    let mut archive = match zip::ZipArchive::new(file) {
        Ok(a) => a,
        Err(_) => return meta,
    };

    let names: Vec<String> = (0..archive.len())
        .filter_map(|i| archive.by_index(i).ok().map(|f| f.name().to_string()))
        .collect();

    let mut opf_path = String::new();
    if let Ok(mut container) = archive.by_name("META-INF/container.xml") {
        let mut buf = Vec::new();
        if container.read_to_end(&mut buf).is_ok() {
            let text = String::from_utf8_lossy(&buf);
            let re = FULL_PATH_RE
                .get_or_init(|| Regex::new(r#"(?i)full-path=["']([^"']+)["']"#).unwrap());
            if let Some(caps) = re.captures(&text) {
                opf_path = caps[1].to_string();
            } else {
                opf_path = "content.opf".to_string();
            }
        }
    } else if let Some(cand) = names.iter().find(|n| n.to_lowercase().ends_with(".opf")) {
        opf_path = cand.clone();
    }

    if !opf_path.is_empty() && !names.iter().any(|n| n == &opf_path) {
        if let Some(found) = names.iter().find(|n| n.eq_ignore_ascii_case(&opf_path)) {
            opf_path = found.clone();
        }
    }

    if opf_path.is_empty() {
        return meta;
    }

    let mut opf_bytes = Vec::new();
    if let Ok(mut f) = archive.by_name(&opf_path) {
        let _ = f.read_to_end(&mut opf_bytes);
    } else {
        return meta;
    }
    let opf_text = String::from_utf8_lossy(&opf_bytes);

    let title_re =
        TITLE_RE.get_or_init(|| Regex::new(r"(?i)<dc:title[^>]*>([^<]+)</dc:title>").unwrap());
    if let Some(c) = title_re.captures(&opf_text) {
        meta.title = html_escape::decode_html_entities(c[1].trim()).into_owned();
    }

    let author_re =
        AUTHOR_RE.get_or_init(|| Regex::new(r"(?i)<dc:creator[^>]*>([^<]+)</dc:creator>").unwrap());
    if let Some(c) = author_re.captures(&opf_text) {
        meta.author = html_escape::decode_html_entities(c[1].trim()).into_owned();
    }

    let desc_re = DESC_RE.get_or_init(|| {
        Regex::new(r"(?is)<dc:description[^>]*>(.*?)</dc:description>").unwrap()
    });
    if let Some(c) = desc_re.captures(&opf_text) {
        let tag_re = TAG_RE.get_or_init(|| Regex::new(r"<[^>]+>").unwrap());
        let ws_re = WS_RE.get_or_init(|| Regex::new(r"\s+").unwrap());
        let stripped = tag_re.replace_all(&c[1], " ");
        let collapsed = ws_re.replace_all(&stripped, " ");
        meta.description = html_escape::decode_html_entities(collapsed.trim()).into_owned();
    }

    let pub_re = PUB_RE
        .get_or_init(|| Regex::new(r"(?i)<dc:publisher[^>]*>([^<]+)</dc:publisher>").unwrap());
    if let Some(c) = pub_re.captures(&opf_text) {
        meta.publisher = html_escape::decode_html_entities(c[1].trim()).into_owned();
    }

    let date_re =
        DATE_RE.get_or_init(|| Regex::new(r"(?i)<dc:date[^>]*>([^<]+)</dc:date>").unwrap());
    if let Some(c) = date_re.captures(&opf_text) {
        meta.published_date = html_escape::decode_html_entities(c[1].trim()).into_owned();
    }

    let spine_re = SPINE_RE.get_or_init(|| Regex::new(r"(?i)<itemref\b").unwrap());
    meta.spine_count = spine_re.find_iter(&opf_text).count() as i64;

    meta
}

pub struct LibraryScanner {
    pub db: Arc<Database>,
    runtime_active_id: RwLock<String>,
    scan_lock: Mutex<()>,
}

impl LibraryScanner {
    pub fn new(db: Arc<Database>) -> Self {
        Self {
            db,
            runtime_active_id: RwLock::new(String::new()),
            scan_lock: Mutex::new(()),
        }
    }

    pub fn get_libraries(&self) -> Vec<Library> {
        self.db.get_libraries()
    }

    pub fn get_library_by_id(&self, id: &str) -> Option<Library> {
        self.db.get_library(id)
    }

    pub fn get_active_library_id(&self) -> String {
        self.runtime_active_id.read().unwrap().clone()
    }

    pub fn get_active_library(&self) -> Option<Library> {
        let active_id = self.get_active_library_id();
        if active_id.is_empty() {
            return None;
        }
        self.db.get_library(&active_id)
    }

    pub fn set_active_library(&self, library_id: &str) -> bool {
        if self.db.get_library(library_id).is_some() {
            *self.runtime_active_id.write().unwrap() = library_id.to_string();
            true
        } else {
            false
        }
    }

    pub fn get_library_path(&self) -> String {
        if let Some(active) = self.get_active_library()
            && !active.path.is_empty()
        {
            return active.path;
        }
        self.db
            .get_libraries()
            .into_iter()
            .next()
            .map(|l| l.path)
            .unwrap_or_default()
    }

    pub fn add_library(&self, name: &str, path: &str, set_active: bool) -> Library {
        let clean_path = expand_and_normalize_path(path).to_string_lossy().to_string();
        let trimmed_name = name.trim();
        let clean_name = if !trimmed_name.is_empty() {
            trimmed_name.to_string()
        } else {
            Path::new(&clean_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Books")
                .to_string()
        };

        let existing = self.db.get_libraries();
        let lib_id = if existing.is_empty() {
            "default".to_string()
        } else {
            format!("lib_{}", &Uuid::new_v4().simple().to_string()[..8])
        };

        let new_lib = self.db.add_library(&lib_id, &clean_name, &clean_path);
        if set_active {
            *self.runtime_active_id.write().unwrap() = lib_id;
        }
        new_lib
    }

    pub fn update_library(
        &self,
        library_id: &str,
        name: Option<&str>,
        path: Option<&str>,
    ) -> Option<Library> {
        let clean_path = path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|p| expand_and_normalize_path(p).to_string_lossy().to_string());
        self.db
            .update_library(library_id, name, clean_path.as_deref())
    }

    pub fn remove_library(&self, library_id: &str) -> bool {
        let ok = self.db.delete_library(library_id);
        if ok {
            let mut active = self.runtime_active_id.write().unwrap();
            if *active == library_id {
                active.clear();
            }
        }
        ok
    }

    pub fn set_library_path(&self, path: &str) -> String {
        let clean = path.trim();
        let norm = if clean.is_empty() {
            String::new()
        } else {
            expand_and_normalize_path(clean).to_string_lossy().to_string()
        };
        if let Some(active) = self.get_active_library() {
            self.db.update_library(&active.id, None, Some(&norm));
        } else {
            self.add_library("Default Library", &norm, true);
        }
        self.invalidate_cache(None);
        norm
    }

    pub fn resolve_library(&self, library_id: Option<&str>) -> (String, String) {
        if let Some(lid) = library_id
            && !lid.is_empty()
        {
            if let Some(lib) = self.db.get_library(lid)
                && !lib.path.is_empty()
            {
                return (lib.id, lib.path);
            }
            return (lid.to_string(), String::new());
        }
        if let Some(active) = self.get_active_library()
            && !active.path.is_empty()
        {
            return (active.id, active.path);
        }
        let path = self.get_library_path();
        let id = self
            .db
            .get_libraries()
            .into_iter()
            .next()
            .map(|l| l.id)
            .unwrap_or_else(|| "default".to_string());
        (id, path)
    }

    fn get_epub_metadata(&self, epub_path: &Path, mtime: f64) -> EpubMetadata {
        let cache_key = format!("{}:::{}", epub_path.to_string_lossy(), mtime);
        if let Some(cached) = self.db.get_epub_metadata(&cache_key)
            && cached.spine_count > 0
        {
            return cached;
        }
        let meta = read_epub_metadata_from_disk(epub_path);
        self.db.set_epub_metadata(&cache_key, &meta);
        meta
    }

    pub fn estimate_epub_percent(&self, epub_path: &str, cfi: &str) -> Option<f64> {
        static CFI_SPINE_RE: OnceLock<Regex> = OnceLock::new();
        let p = Path::new(epub_path);
        if epub_path.is_empty() || !p.is_file() || cfi.is_empty() {
            return None;
        }
        let re = CFI_SPINE_RE.get_or_init(|| Regex::new(r"/6/(\d+)!").unwrap());
        let caps = re.captures(cfi)?;
        let child_num: i64 = caps[1].parse().ok()?;
        let spine_index = ((child_num / 2) - 1).max(0);
        let mtime = fs::metadata(p)
            .ok()?
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_secs_f64();
        let meta = self.get_epub_metadata(p, mtime);
        if meta.spine_count > 0 {
            let pct = ((spine_index as f64 / meta.spine_count as f64) * 100.0).clamp(0.0, 100.0);
            Some((pct * 10.0).round() / 10.0)
        } else {
            None
        }
    }

    fn scan_disk(&self, lib_id: &str, lib_path: &str) {
        let root = Path::new(lib_path);
        if lib_path.is_empty() || !root.is_dir() {
            self.db.save_catalog(lib_id, &[], &[]);
            return;
        }

        let mut entries: Vec<(String, PathBuf)> = match fs::read_dir(root) {
            Ok(rd) => rd
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_str()?.to_string();
                    Some((name, e.path()))
                })
                .collect(),
            Err(_) => {
                self.db.save_catalog(lib_id, &[], &[]);
                return;
            }
        };
        entries.sort_by(|a, b| a.0.cmp(&b.0));

        let mut folders: Vec<Folder> = Vec::new();
        let mut books: Vec<Book> = Vec::new();

        // Direct books in root directory
        let root_books: Vec<&(String, PathBuf)> = entries
            .iter()
            .filter(|(name, p)| is_book_file(name) && p.is_file())
            .collect();

        if !root_books.is_empty() {
            let sample_covers: Vec<String> = root_books
                .iter()
                .take(4)
                .map(|(fname, _)| format!("/api/cover/{}", compute_book_id("_general", fname, lib_id)))
                .collect();
            folders.push(Folder {
                id: "_general".to_string(),
                library_id: lib_id.to_string(),
                original_name: "General".to_string(),
                custom_name: String::new(),
                icon: "BookOpen".to_string(),
                book_count: root_books.len() as i64,
                sample_covers,
                folder: "_general".to_string(),
                shelf: "_general".to_string(),
                name: "General".to_string(),
            });

            for (fname, full_path) in root_books {
                books.push(self.build_book_entry(lib_id, "_general", fname, full_path));
            }
        }

        for (entry_name, shelf_dir) in &entries {
            if !shelf_dir.is_dir() {
                continue;
            }
            let mut filenames: Vec<String> = match fs::read_dir(shelf_dir) {
                Ok(rd) => rd
                    .flatten()
                    .filter_map(|e| e.file_name().to_str().map(String::from))
                    .filter(|n| is_book_file(n))
                    .collect(),
                Err(_) => Vec::new(),
            };
            filenames.sort();

            if !filenames.is_empty() {
                let orig_name = format_shelf_name(entry_name);
                let sample_covers: Vec<String> = filenames
                    .iter()
                    .take(4)
                    .map(|fname| {
                        format!(
                            "/api/cover/{}",
                            compute_book_id(entry_name, fname, lib_id)
                        )
                    })
                    .collect();

                folders.push(Folder {
                    id: entry_name.clone(),
                    library_id: lib_id.to_string(),
                    original_name: orig_name.clone(),
                    custom_name: String::new(),
                    icon: String::new(),
                    book_count: filenames.len() as i64,
                    sample_covers,
                    folder: entry_name.clone(),
                    shelf: entry_name.clone(),
                    name: orig_name,
                });

                for fname in &filenames {
                    let full_path = shelf_dir.join(fname);
                    books.push(self.build_book_entry(lib_id, entry_name, fname, &full_path));
                }
            }
        }

        self.db.save_catalog(lib_id, &folders, &books);
    }

    fn build_book_entry(
        &self,
        lib_id: &str,
        folder_id: &str,
        fname: &str,
        full_path: &Path,
    ) -> Book {
        let (size, mtime) = match fs::metadata(full_path) {
            Ok(md) => {
                let sz = md.len() as i64;
                let mt = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0);
                (sz, mt)
            }
            Err(_) => (0, 0.0),
        };

        let is_epub = fname.to_lowercase().ends_with(".epub");
        let meta = if is_epub {
            self.get_epub_metadata(full_path, mtime)
        } else {
            EpubMetadata::default()
        };

        let title = if !meta.title.is_empty() {
            meta.title
        } else {
            clean_title(fname)
        };
        let book_id = compute_book_id(folder_id, fname, lib_id);
        let disp = format_shelf_name(folder_id);

        Book {
            id: book_id,
            library_id: lib_id.to_string(),
            folder_id: folder_id.to_string(),
            title,
            author: meta.author,
            format: if is_epub { "epub" } else { "pdf" }.to_string(),
            filename: fname.to_string(),
            size_bytes: size,
            size_formatted: format_size(size),
            modified_time: mtime,
            path: full_path.to_string_lossy().to_string(),
            description: meta.description,
            publisher: meta.publisher,
            published_date: meta.published_date,
            shelf: folder_id.to_string(),
            shelf_display: disp.clone(),
            folder: folder_id.to_string(),
            folder_display: disp,
        }
    }

    pub fn get_folders(&self, library_id: Option<&str>, force_scan: bool) -> Vec<Folder> {
        let (lib_id, lib_path) = self.resolve_library(library_id);
        if lib_path.is_empty() || !Path::new(&lib_path).is_dir() {
            return Vec::new();
        }
        let _guard = self.scan_lock.lock().unwrap();
        let mut folders = self.db.get_folders(&lib_id);
        if force_scan || folders.is_empty() {
            self.scan_disk(&lib_id, &lib_path);
            folders = self.db.get_folders(&lib_id);
        }
        folders
    }

    pub fn get_books(
        &self,
        folder_filter: Option<&str>,
        library_id: Option<&str>,
        force_scan: bool,
    ) -> Vec<Book> {
        let (lib_id, lib_path) = self.resolve_library(library_id);
        if lib_path.is_empty() || !Path::new(&lib_path).is_dir() {
            return Vec::new();
        }
        let _guard = self.scan_lock.lock().unwrap();
        let folders = self.db.get_folders(&lib_id);
        if force_scan || folders.is_empty() {
            self.scan_disk(&lib_id, &lib_path);
        }
        self.db.get_books(&lib_id, folder_filter)
    }

    pub fn find_book(&self, book_id: &str, library_id: Option<&str>) -> Option<Book> {
        let lib_id = library_id.map(|lid| self.resolve_library(Some(lid)).0);
        self.db.find_book(book_id, lib_id.as_deref())
    }

    pub fn set_shelf_alias(
        &self,
        shelf_id: &str,
        custom_name: &str,
        library_id: Option<&str>,
    ) -> String {
        let (lib_id, _) = self.resolve_library(library_id);
        self.db.set_folder_alias(&lib_id, shelf_id, custom_name)
    }

    pub fn get_shelf_display_name(&self, shelf_id: &str, library_id: Option<&str>) -> String {
        let (lib_id, _) = self.resolve_library(library_id);
        self.db.get_folder_alias(&lib_id, shelf_id)
    }

    pub fn set_shelf_icon(&self, shelf_id: &str, icon: &str, library_id: Option<&str>) -> String {
        let (lib_id, _) = self.resolve_library(library_id);
        self.db.set_folder_icon(&lib_id, shelf_id, icon)
    }

    pub fn invalidate_cache(&self, library_id: Option<&str>) {
        let _guard = self.scan_lock.lock().unwrap();
        self.db.invalidate_catalog(library_id);
    }

    pub fn rescan_library(&self, library_id: Option<&str>) -> Value {
        let _guard = self.scan_lock.lock().unwrap();
        let mut stats = Map::new();
        if let Some(lid) = library_id {
            let (resolved_id, lib_path) = self.resolve_library(Some(lid));
            self.scan_disk(&resolved_id, &lib_path);
            let folders = self.db.get_folders(&resolved_id);
            let books = self.db.get_books(&resolved_id, None);
            stats.insert(
                resolved_id,
                json!({ "folders": folders.len(), "books": books.len() }),
            );
        } else {
            for lib in self.db.get_libraries() {
                self.scan_disk(&lib.id, &lib.path);
                let folders = self.db.get_folders(&lib.id);
                let books = self.db.get_books(&lib.id, None);
                stats.insert(
                    lib.id,
                    json!({ "folders": folders.len(), "books": books.len() }),
                );
            }
        }
        Value::Object(stats)
    }
}
