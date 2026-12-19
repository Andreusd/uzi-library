use image::DynamicImage;
use pdfium_render::prelude::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, mpsc};
use tracing::{debug, info, warn};

type PdfJob = Box<dyn FnOnce(Option<&Pdfium>) + Send + 'static>;

static PDFIUM_TX: OnceLock<mpsc::Sender<PdfJob>> = OnceLock::new();

#[derive(Debug, Clone, Default)]
pub struct PdfInfo {
    pub total_pages: i64,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub creator: Option<String>,
    pub creation_date: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct PdfContext {
    pub toc: Vec<String>,
    pub current_title: String,
    pub current_text: String,
    pub prev_title: String,
    pub prev_text: String,
    pub next_title: String,
    pub next_text: String,
}

fn find_pdfium_library_paths() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(env_path) = std::env::var("PDFIUM_LIB_PATH")
        && !env_path.trim().is_empty()
    {
        candidates.push(PathBuf::from(env_path.trim()));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("libpdfium.so"));
        candidates.push(dir.join("libs").join("libpdfium.so"));
        if let Some(parent) = dir.parent() {
            candidates.push(parent.join("libs").join("libpdfium.so"));
            if let Some(gp) = parent.parent() {
                candidates.push(gp.join("libs").join("libpdfium.so"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("libs").join("libpdfium.so"));
        candidates.push(cwd.join("libpdfium.so"));
        // Fallback to existing .venv pypdfium2_raw if present
        if let Ok(rd) = std::fs::read_dir(cwd.join(".venv/lib")) {
            for entry in rd.flatten() {
                let p = entry
                    .path()
                    .join("site-packages/pypdfium2_raw/libpdfium.so");
                if p.is_file() {
                    candidates.push(p);
                }
            }
        }
    }
    candidates
}

fn init_pdfium_on_worker() -> Option<Pdfium> {
    for cand in find_pdfium_library_paths() {
        if cand.is_file() {
            match Pdfium::bind_to_library(&cand) {
                Ok(bindings) => {
                    info!("Loaded PDFium library from {}", cand.display());
                    return Some(Pdfium::new(bindings));
                }
                Err(e) => {
                    debug!("Failed loading PDFium from {}: {}", cand.display(), e);
                }
            }
        }
    }
    if let Ok(bindings) = Pdfium::bind_to_system_library() {
        info!("Loaded PDFium from system library path");
        return Some(Pdfium::new(bindings));
    }
    warn!("libpdfium not found; PDF rendering and text extraction will fall back.");
    None
}

fn with_pdfium<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&Pdfium) -> Option<R> + Send + 'static,
    R: Send + 'static,
{
    let tx = PDFIUM_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<PdfJob>();
        std::thread::Builder::new()
            .name("pdfium-worker".into())
            .spawn(move || {
                let pdfium = init_pdfium_on_worker();
                while let Ok(job) = rx.recv() {
                    job(pdfium.as_ref());
                }
            })
            .expect("spawn pdfium-worker thread");
        tx
    });

    let (res_tx, res_rx) = mpsc::sync_channel::<Option<R>>(1);
    tx.send(Box::new(move |pdfium_opt| {
        let res = pdfium_opt.and_then(f);
        let _ = res_tx.send(res);
    }))
    .ok()?;
    res_rx.recv().ok().flatten()
}

pub fn render_first_page(pdf_path: &Path, scale: f32) -> Option<DynamicImage> {
    let path = pdf_path.to_path_buf();
    with_pdfium(move |pdfium| {
        let doc = pdfium.load_pdf_from_file(&path, None).ok()?;
        let page = doc.pages().first().ok()?;
        let width_px = (page.width().value * scale).round().max(100.0) as i32;
        let render_cfg = PdfRenderConfig::new()
            .set_target_width(width_px)
            .set_maximum_height(1200);
        let bitmap = page.render_with_config(&render_cfg).ok()?;
        Some(bitmap.as_image())
    })
}

pub fn get_pdf_info(pdf_path: &Path) -> Option<PdfInfo> {
    let path = pdf_path.to_path_buf();
    with_pdfium(move |pdfium| {
        let doc = pdfium.load_pdf_from_file(&path, None).ok()?;
        let total_pages = doc.pages().len() as i64;
        let meta = doc.metadata();

        let clean_meta = |tag: PdfDocumentMetadataTagType| -> Option<String> {
            let val = meta.get(tag)?.value().trim().to_string();
            if val.is_empty() {
                None
            } else {
                Some(val)
            }
        };

        let author = clean_meta(PdfDocumentMetadataTagType::Author)
            .filter(|a| !a.chars().any(|c| (c as u32) < 32));
        let subject = clean_meta(PdfDocumentMetadataTagType::Subject).filter(|s| s != "None");
        let creator = clean_meta(PdfDocumentMetadataTagType::Creator);
        let creation_date = clean_meta(PdfDocumentMetadataTagType::CreationDate);

        Some(PdfInfo {
            total_pages,
            author,
            subject,
            creator,
            creation_date,
        })
    })
}

pub fn extract_pdf_context(
    pdf_path: &Path,
    page_hint: Option<i64>,
    max_chars: usize,
) -> PdfContext {
    if !pdf_path.is_file() {
        return PdfContext::default();
    }
    let path = pdf_path.to_path_buf();
    with_pdfium(move |pdfium| {
        let mut ctx = PdfContext::default();
        let doc = pdfium.load_pdf_from_file(&path, None).ok()?;
        let total_pages = doc.pages().len() as usize;
        if total_pages == 0 {
            return Some(ctx);
        }

        let target_page = page_hint.unwrap_or(1).clamp(1, total_pages as i64) as usize;
        let target_idx = (target_page - 1) as u16;

        if let Ok(page) = doc.pages().get(target_idx)
            && let Ok(text) = page.text()
        {
            let t = text.all().trim().to_string();
            ctx.current_title = format!("Página {target_page}");
            ctx.current_text = t.chars().take(max_chars).collect();
        }

        if target_idx > 0
            && let Ok(page) = doc.pages().get(target_idx - 1)
            && let Ok(text) = page.text()
        {
            let t = text.all().trim().to_string();
            let char_count = t.chars().count();
            ctx.prev_title = format!("Página {}", target_page - 1);
            ctx.prev_text = if char_count > 1200 {
                t.chars().skip(char_count - 1200).collect()
            } else {
                t
            };
        }

        if (target_idx as usize) + 1 < total_pages
            && let Ok(page) = doc.pages().get(target_idx + 1)
            && let Ok(text) = page.text()
        {
            let t = text.all().trim().to_string();
            ctx.next_title = format!("Página {}", target_page + 1);
            ctx.next_text = t.chars().take(1200).collect();
        }

        let mut toc = Vec::new();
        for bookmark in doc.bookmarks().iter() {
            if let Some(title) = bookmark.title() {
                let cleaned = title.trim();
                if !cleaned.is_empty() {
                    toc.push(cleaned.to_string());
                    if toc.len() >= 30 {
                        break;
                    }
                }
            }
        }
        ctx.toc = toc;
        Some(ctx)
    })
    .unwrap_or_default()
}

pub fn search_pdf_text(
    pdf_path: &Path,
    query: &str,
    page_hint: Option<i64>,
    max_results: usize,
    extract_snippets: fn(&str, &str, usize) -> Vec<String>,
) -> Vec<Value> {
    let clean_q = query.trim().to_string();
    if !pdf_path.is_file() || clean_q.is_empty() {
        return Vec::new();
    }
    let path = pdf_path.to_path_buf();

    with_pdfium(move |pdfium| {
        let doc = pdfium.load_pdf_from_file(&path, None).ok()?;
        let total_pages = doc.pages().len() as usize;
        if total_pages == 0 {
            return Some(Vec::new());
        }

        let max_page = page_hint
            .map(|p| (p.max(1) as usize).min(total_pages))
            .unwrap_or(total_pages);

        let mut results = Vec::new();
        for p_num in 1..=max_page {
            if let Ok(page) = doc.pages().get((p_num - 1) as u16)
                && let Ok(text) = page.text()
            {
                let page_text = text.all();
                let trimmed = page_text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let snippets = extract_snippets(trimmed, &clean_q, 2);
                for snip in snippets {
                    results.push(json!({
                        "page": p_num,
                        "chapter": format!("Página {p_num}"),
                        "snippet": snip,
                    }));
                    if results.len() >= max_results {
                        return Some(results);
                    }
                }
            }
        }
        Some(results)
    })
    .unwrap_or_default()
}
