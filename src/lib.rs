pub mod ai;
pub mod covers;
pub mod crypto;
pub mod db;
pub mod lookup;
pub mod models;
pub mod pdf;
pub mod routes;
pub mod scanner;
pub mod state;
pub mod tray;

use crate::ai::AiManager;
use crate::covers::CoverManager;
use crate::db::Database;
use crate::lookup::LookupManager;
use crate::scanner::LibraryScanner;
use crate::state::AppState;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use tokio::sync::Notify;

pub fn create_app_state(
    project_root: PathBuf,
    db_path: PathBuf,
    covers_dir: PathBuf,
    tts_cache_dir: PathBuf,
    seed_default_library: bool,
) -> Result<AppState, String> {
    let db = Arc::new(Database::open(db_path, seed_default_library)?);
    let scanner = Arc::new(LibraryScanner::new(db.clone()));
    let cover_mgr = Arc::new(CoverManager::new(covers_dir));
    let http_client = reqwest::Client::builder()
        .pool_max_idle_per_host(4)
        .build()
        .map_err(|e| format!("Failed creating HTTP client: {e}"))?;
    let lookup_mgr = Arc::new(LookupManager::new(db.clone(), http_client.clone()));
    let ai_mgr = Arc::new(AiManager::new(db.clone(), http_client.clone()));
    let client_dist = project_root.join("client").join("dist");

    Ok(AppState {
        db,
        scanner,
        cover_mgr,
        lookup_mgr,
        ai_mgr,
        http_client,
        project_root,
        client_dist,
        tts_cache_dir,
        last_activity: Arc::new(AtomicU64::new(0)),
        tray_notify: Arc::new(Notify::new()),
    })
}
