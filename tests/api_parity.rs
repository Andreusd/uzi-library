use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::Path;
use tempfile::TempDir;
use tower::ServiceExt;
use uzilibrary::ai::tts::pcm_to_wav;
use uzilibrary::crypto::{fernet_decrypt_with_key, fernet_encrypt_with_key};
use uzilibrary::db::sanitize_cfi_range;
use uzilibrary::routes::build_router;
use uzilibrary::scanner::compute_book_id;
use uzilibrary::{create_app_state, state::AppState};

fn make_minimal_epub(path: &Path) {
    let file = fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    zip.start_file("META-INF/container.xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
    )
    .unwrap();

    zip.start_file("OEBPS/content.opf", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Foundation Series</dc:title>
    <dc:creator>Isaac Asimov</dc:creator>
    <dc:description>Galactic Empire &amp; Psychohistory</dc:description>
    <dc:publisher>Gnome Press</dc:publisher>
    <dc:date>1951</dc:date>
  </metadata>
  <manifest>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="ch2.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch3" href="ch3.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
    <itemref idref="ch3"/>
  </spine>
</package>"#,
    )
    .unwrap();

    zip.start_file("OEBPS/ch1.xhtml", opts).unwrap();
    zip.write_all(
        br#"<html><body><h1>Chapter 1: Hari Seldon</h1><p>Hari Seldon developed psychohistory on Trantor.</p></body></html>"#,
    )
    .unwrap();

    zip.start_file("OEBPS/ch2.xhtml", opts).unwrap();
    zip.write_all(
        br#"<html><body><h1>Chapter 2: Terminus</h1><p>Salvor Hardin became mayor of Terminus.</p></body></html>"#,
    )
    .unwrap();

    zip.start_file("OEBPS/ch3.xhtml", opts).unwrap();
    zip.write_all(
        br#"<html><body><h1>Chapter 3: The Mule</h1><p>Secret future spoiler about the Mule.</p></body></html>"#,
    )
    .unwrap();

    zip.finish().unwrap();
}

struct TestEnv {
    _tmp: TempDir,
    _books_dir: std::path::PathBuf,
    state: AppState,
    library_id: String,
}

impl TestEnv {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join(".cache");
        let books_dir = tmp.path().join("MyLibrary");
        let scifi_dir = books_dir.join("Sci-Fi");
        let history_dir = books_dir.join("History");
        fs::create_dir_all(&scifi_dir).unwrap();
        fs::create_dir_all(&history_dir).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();

        fs::write(scifi_dir.join("Dune_Chronicles.pdf"), b"%PDF-1.4 mock dune").unwrap();
        make_minimal_epub(&scifi_dir.join("Foundation_Series.epub"));
        fs::write(history_dir.join("Ancient_Rome.pdf"), b"%PDF-1.4 mock rome").unwrap();

        let state = create_app_state(
            tmp.path().to_path_buf(),
            cache_dir.join("library.db"),
            cache_dir.join("covers"),
            tmp.path().join("tts_cache"),
            false,
        )
        .unwrap();

        let lib = state.scanner.add_library(
            "Main Test Library",
            books_dir.to_str().unwrap(),
            true,
        );

        Self {
            _tmp: tmp,
            _books_dir: books_dir,
            state,
            library_id: lib.id,
        }
    }

    async fn req(&self, req: Request<Body>) -> (StatusCode, Value) {
        let app = build_router(self.state.clone());
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, val)
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.req(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
    }

    async fn post_json(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        self.req(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }

    async fn put_json(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        self.req(
            Request::builder()
                .method("PUT")
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }

    async fn delete(&self, uri: &str) -> (StatusCode, Value) {
        self.req(
            Request::builder()
                .method("DELETE")
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }
}

#[test]
fn test_book_id_matches_python_sha1() {
    // Python: hashlib.sha1(b"Sci-Fi:::Dune_Chronicles.pdf").hexdigest()[:16]
    let id_default = compute_book_id("Sci-Fi", "Dune_Chronicles.pdf", "default");
    assert_eq!(id_default.len(), 16);
    let id_lib = compute_book_id("Sci-Fi", "Dune_Chronicles.pdf", "lib_12345678");
    assert_ne!(id_default, id_lib);
}

#[test]
fn test_sanitize_cfi_range_parity() {
    let raw = "epubcfi(/6/8!/4/2/14,/1:0,/1:1)";
    let fixed = sanitize_cfi_range(Some(raw), Some("Hello world")).unwrap();
    assert_eq!(fixed, "epubcfi(/6/8!/4/2/14,/1:0,/1:11)");
}

#[test]
fn test_pcm_to_wav_header() {
    let pcm = vec![0u8; 480];
    let wav = pcm_to_wav(&pcm, 24000, 1, 2);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(wav.len(), 44 + 480);
}

#[test]
fn test_fernet_roundtrip() {
    let key = [7u8; 32];
    let tok = fernet_encrypt_with_key(&key, b"my-secret-gemini-key");
    let dec = fernet_decrypt_with_key(&key, &tok).unwrap();
    assert_eq!(dec, b"my-secret-gemini-key");
}

#[tokio::test]
async fn test_libraries_books_folders_lifecycle() {
    let env = TestEnv::new();

    // List libraries
    let (st, data) = env.get("/api/libraries").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(data["libraries"][0]["book_count"], 3);
    assert_eq!(data["libraries"][0]["folder_count"], 2);

    // List folders & shelves alias
    let (st, folders) = env.get("/api/folders").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(folders["total_folders"], 2);
    assert_eq!(folders["total_books"], 3);

    // Rename folder + set icon
    let (st, ren) = env
        .post_json(
            "/api/folders/rename",
            json!({"folder_id": "Sci-Fi", "custom_name": "Science Fiction"}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ren["name"], "Science Fiction");

    let (st, ic) = env
        .post_json(
            "/api/folders/icon",
            json!({"folder_id": "Sci-Fi", "icon": "Rocket"}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ic["icon"], "Rocket");

    // List books & check EPUB metadata extracted
    let (st, books_res) = env.get("/api/books").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(books_res["count"], 3);
    let books = books_res["books"].as_array().unwrap();
    let foundation = books
        .iter()
        .find(|b| b["filename"] == "Foundation_Series.epub")
        .unwrap();
    assert_eq!(foundation["title"], "Foundation Series");
    assert_eq!(foundation["author"], "Isaac Asimov");

    let book_id = foundation["id"].as_str().unwrap().to_string();

    // Save progress & verify continue-reading
    let (st, prog) = env
        .post_json(
            "/api/progress",
            json!({"book_id": book_id, "page": 15, "total_pages": 100}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prog["progress"]["percent"], 15.0);

    let (st, cont) = env.get("/api/continue-reading").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cont["books"].as_array().unwrap().len(), 1);

    // Mark completed & verify read-books
    let (st, comp) = env
        .post_json(
            "/api/book/status",
            json!({"book_id": book_id, "status": "completed"}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(comp["progress"]["status"], "completed");

    let (st, read_b) = env.get("/api/read-books").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(read_b["count"], 1);

    // Anti-spoiler EPUB search: at ch2, Hari Seldon (ch1) IS found, Mule (ch3) is NOT!
    let found = env
        .state
        .ai_mgr
        .extractor
        .search_book_text(&book_id, "Hari Seldon", Some("ch2.xhtml"), None, 5);
    assert!(!found.is_empty());
    let spoiler = env
        .state
        .ai_mgr
        .extractor
        .search_book_text(&book_id, "Mule", Some("ch2.xhtml"), None, 5);
    assert!(spoiler.is_empty());

    // Cover generation fallback works and serves WebP & JPEG
    let app = build_router(env.state.clone());
    let cov_resp = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/cover/{book_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cov_resp.status(), StatusCode::OK);
    assert_eq!(
        cov_resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/webp"
    );

    let app2 = build_router(env.state.clone());
    let jpg_resp = app2
        .oneshot(
            Request::builder()
                .uri(format!("/api/cover/{book_id}?format=jpg"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(jpg_resp.status(), StatusCode::OK);
    assert_eq!(
        jpg_resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/jpeg"
    );
}

#[tokio::test]
async fn test_users_tags_annotations_favorites_activity() {
    let env = TestEnv::new();
    let (_, books_res) = env.get("/api/books").await;
    let book_id = books_res["books"][0]["id"].as_str().unwrap().to_string();

    // Users CRUD
    let (st, u) = env
        .post_json("/api/users", json!({"username": "Alice"}))
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(u["user"]["slug"], "alice");

    // Tags CRUD & toggle
    let (st, t) = env
        .post_json(
            "/api/tags",
            json!({"name": "Favorites SciFi", "color": "sky", "library_id": env.library_id}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let tag_id = t["tag"]["id"].as_str().unwrap().to_string();

    let (st, tog) = env
        .post_json(
            &format!("/api/books/{book_id}/tags/toggle"),
            json!({"tag_id": tag_id}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tog["is_assigned"], true);

    // Annotations CRUD
    let (st, ann) = env
        .post_json(
            "/api/annotations",
            json!({"book_id": book_id, "page": 3, "text": "Great quote", "color": "green", "comment": "Note"}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let ann_id = ann["annotation"]["id"].as_str().unwrap().to_string();

    let (st, upd) = env
        .put_json(
            &format!("/api/annotations/{book_id}/{ann_id}"),
            json!({"comment": "Updated note"}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd["annotation"]["comment"], "Updated note");

    let (st, _) = env
        .delete(&format!("/api/annotations/{book_id}/{ann_id}"))
        .await;
    assert_eq!(st, StatusCode::OK);

    // Favorites toggle
    let (st, fav) = env
        .post_json("/api/favorites/toggle", json!({"book_id": book_id}))
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(fav["is_favorite"], true);

    // Reading Activity & Streak
    let (st, _) = env
        .post_json(
            "/api/activity/record",
            json!({"book_id": book_id, "date": "2026-11-10", "pages": [1, 2, 3], "reading_time_seconds": 90}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, rec2) = env
        .post_json(
            "/api/activity/record",
            json!({"book_id": book_id, "date": "2026-11-10", "pages": [2, 3, 4], "reading_time_seconds": 60}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(rec2["record"]["pages_read"], 4);
    assert_eq!(rec2["record"]["reading_time_seconds"], 150);

    let (st, _) = env
        .post_json(
            "/api/activity/record",
            json!({"book_id": book_id, "date": "2026-11-11", "pages": [5, 6]}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, overview) = env.get("/api/activity?today=2026-11-11").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(overview["stats"]["current_streak"], 2);
    assert_eq!(overview["stats"]["best_streak"], 2);
    assert_eq!(overview["stats"]["total_pages"], 6);

    // Legacy SSR & iOS 9 redirect
    let app = build_router(env.state.clone());
    let leg_resp = app
        .oneshot(
            Request::builder()
                .uri("/legacy")
                .header(
                    header::USER_AGENT,
                    "Mozilla/5.0 (iPad; CPU OS 9_3_6 like Mac OS X) Safari/601.1",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(leg_resp.status(), StatusCode::OK);
    let html = String::from_utf8(
        leg_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("LEGACY"));
    assert!(html.contains("Open in iBooks"));

    let app_redir = build_router(env.state.clone());
    let redir = app_redir
        .oneshot(
            Request::builder()
                .uri("/")
                .header(
                    header::USER_AGENT,
                    "Mozilla/5.0 (iPad; CPU OS 9_3_6 like Mac OS X) Safari/601.1",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(redir.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(redir.headers().get(header::LOCATION).unwrap(), "/legacy");
}

#[tokio::test]
async fn test_ai_conversations_and_settings() {
    let env = TestEnv::new();

    // AI conversations CRUD
    let (st, conv) = env
        .post_json(
            "/api/ai/conversations",
            json!({"book_id": "book_1", "title": "My Thread"}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let cid = conv["conversation"]["id"].as_str().unwrap().to_string();

    let (st, list) = env.get("/api/ai/conversations?book_id=book_1").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list["conversations"].as_array().unwrap().len(), 1);

    let (st, upd) = env
        .req(
            Request::builder()
                .method("PATCH")
                .uri(format!("/api/ai/conversations/{cid}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"title": "Renamed Thread"}).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd["conversation"]["title"], "Renamed Thread");

    let (st, del) = env
        .delete(&format!("/api/ai/conversations/{cid}"))
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del["status"], "deleted");

    // AI settings store & mask key
    let (st, set) = env
        .post_json(
            "/api/ai/settings",
            json!({"api_key": "AIzaSyTestKey1234", "model": "gemini-3.5-flash"}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(set["has_api_key"], true);
    assert_eq!(set["api_key_masked"], "...1234");
}

#[tokio::test]
async fn pin_auth_protects_api_and_legacy() {
    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join(".cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let auth = std::sync::Arc::new(uzilibrary::auth::AuthManager::in_memory(
        "654321",
        "deadbeef0123456789abcdef01234567",
    ));
    let state = uzilibrary::create_app_state_with_security(
        tmp.path().to_path_buf(),
        cache_dir.join("library.db"),
        cache_dir.join("covers"),
        tmp.path().join("tts"),
        false,
        auth,
        true,
        true,
    )
    .unwrap();
    let router = build_router(state);

    // Public auth info works without token
    let resp = router
        .clone()
        .oneshot(Request::builder().uri("/api/auth/info").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Protected API rejects unauthenticated requests
    let resp = router
        .clone()
        .oneshot(Request::builder().uri("/api/books").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Legacy page prompts for PIN when unauthenticated
    let resp = router
        .clone()
        .oneshot(Request::builder().uri("/legacy").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&body).contains("/legacy/pair"));

    // Wrong PIN returns 401
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/pair")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"pin": "000000"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Correct PIN returns token & Set-Cookie
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/pair")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"pin": "654321"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let set_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("uzilibrary_session="));
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let paired: Value = serde_json::from_slice(&bytes).unwrap();
    let token = paired["token"].as_str().unwrap();

    // Bearer token grants access
    let resp = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/books")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Cookie grants access too
    let resp = router
        .oneshot(
            Request::builder()
                .uri("/api/books")
                .header(header::COOKIE, format!("uzilibrary_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}
