use crate::models::Book;
use crate::pdf;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage, imageops::FilterType};
use percent_encoding::percent_decode_str;
use regex::Regex;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use tracing::debug;

pub struct CoverManager {
    pub cache_dir: PathBuf,
    lock: Mutex<()>,
}

impl CoverManager {
    pub fn new(cache_dir: impl AsRef<Path>) -> Self {
        let dir = cache_dir.as_ref().to_path_buf();
        let _ = fs::create_dir_all(&dir);
        Self {
            cache_dir: dir,
            lock: Mutex::new(()),
        }
    }

    pub fn get_cover_path(&self, book_id: &str) -> PathBuf {
        self.cache_dir.join(format!("{book_id}.webp"))
    }

    pub fn get_jpeg_path(&self, book_id: &str) -> PathBuf {
        self.cache_dir.join(format!("{book_id}.jpg"))
    }

    pub fn has_cover(&self, book_id: &str) -> bool {
        let p = self.get_cover_path(book_id);
        fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
    }

    pub fn get_jpeg_cover_path(
        &self,
        book_id: &str,
        original_file_path: Option<&str>,
        title: &str,
    ) -> PathBuf {
        let jpg_path = self.get_jpeg_path(book_id);
        if fs::metadata(&jpg_path).map(|m| m.len() > 0).unwrap_or(false) {
            return jpg_path;
        }

        let mut webp_path = self.get_cover_path(book_id);
        if !fs::metadata(&webp_path).map(|m| m.len() > 0).unwrap_or(false) {
            if let Some(orig) = original_file_path {
                webp_path = self.generate_cover(orig, book_id, title);
            } else {
                return webp_path;
            }
        }

        let _guard = self.lock.lock().unwrap();
        if fs::metadata(&jpg_path).map(|m| m.len() > 0).unwrap_or(false) {
            return jpg_path;
        }

        if let Ok(img) = image::open(&webp_path) {
            let rgb = img.to_rgb8();
            if rgb.save_with_format(&jpg_path, ImageFormat::Jpeg).is_ok() {
                return jpg_path;
            }
        }
        webp_path
    }

    pub fn generate_cover(&self, file_path: &str, book_id: &str, title: &str) -> PathBuf {
        let out_path = self.get_cover_path(book_id);
        if self.has_cover(book_id) {
            return out_path;
        }

        let _guard = self.lock.lock().unwrap();
        if self.has_cover(book_id) {
            return out_path;
        }

        let is_epub = file_path.to_lowercase().ends_with(".epub");
        if is_epub {
            if let Some(bytes) = extract_epub_cover_bytes(Path::new(file_path))
                && let Ok(img) = image::load_from_memory(&bytes)
            {
                let rgb = flatten_to_rgb(&img);
                let resized = resize_thumbnail(DynamicImage::ImageRgb8(rgb), 600, 900);
                if resized.save_with_format(&out_path, ImageFormat::WebP).is_ok() {
                    return out_path;
                }
            }
        } else if let Some(img) = pdf::render_first_page(Path::new(file_path), 1.5) {
            let rgb = flatten_to_rgb(&img);
            if rgb.save_with_format(&out_path, ImageFormat::WebP).is_ok() {
                return out_path;
            }
        }

        let fallback_title = if title.is_empty() { book_id } else { title };
        let book_type = if is_epub { "EPUB BOOK" } else { "PDF BOOK" };
        create_fallback_cover(&out_path, fallback_title, book_type);
        out_path
    }

    pub fn pre_cache_all(self: &Arc<Self>, books: Vec<Book>) {
        if books.is_empty() {
            return;
        }
        let mgr = Arc::clone(self);
        std::thread::Builder::new()
            .name("cover-precache".into())
            .spawn(move || {
                for b in books {
                    if !mgr.has_cover(&b.id) {
                        mgr.generate_cover(&b.path, &b.id, &b.title);
                    }
                }
            })
            .ok();
    }
}

fn flatten_to_rgb(img: &DynamicImage) -> RgbImage {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut rgb = RgbImage::new(w, h);
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = px[3] as u16;
        if a == 255 {
            rgb.put_pixel(x, y, Rgb([px[0], px[1], px[2]]));
        } else {
            let inv = 255 - a;
            let r = ((px[0] as u16 * a + 255 * inv) / 255) as u8;
            let g = ((px[1] as u16 * a + 255 * inv) / 255) as u8;
            let b = ((px[2] as u16 * a + 255 * inv) / 255) as u8;
            rgb.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    rgb
}

fn resize_thumbnail(img: DynamicImage, max_w: u32, max_h: u32) -> DynamicImage {
    if img.width() <= max_w && img.height() <= max_h {
        img
    } else {
        img.resize(max_w, max_h, FilterType::Lanczos3)
    }
}

fn normalize_posix_path(base_dir: &str, href: &str) -> String {
    let combined = if base_dir.is_empty() {
        href.to_string()
    } else {
        format!("{base_dir}/{href}")
    };
    let mut stack: Vec<&str> = Vec::new();
    for part in combined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            p => stack.push(p),
        }
    }
    stack.join("/")
}

fn extract_epub_cover_bytes(epub_path: &Path) -> Option<Vec<u8>> {
    static FULL_PATH_RE: OnceLock<Regex> = OnceLock::new();
    static META_COV_1: OnceLock<Regex> = OnceLock::new();
    static META_COV_2: OnceLock<Regex> = OnceLock::new();
    static PROP_COV_1: OnceLock<Regex> = OnceLock::new();
    static PROP_COV_2: OnceLock<Regex> = OnceLock::new();
    static ITEM_TAG_RE: OnceLock<Regex> = OnceLock::new();
    static HREF_RE: OnceLock<Regex> = OnceLock::new();

    let file = fs::File::open(epub_path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;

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
            opf_path = re
                .captures(&text)
                .map(|c| c[1].to_string())
                .unwrap_or_else(|| "content.opf".to_string());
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
        return None;
    }

    let mut opf_dir = opf_path
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default();

    let mut opf_bytes = Vec::new();
    archive.by_name(&opf_path).ok()?.read_to_end(&mut opf_bytes).ok()?;
    let opf_text = String::from_utf8_lossy(&opf_bytes);

    let mc1 = META_COV_1.get_or_init(|| {
        Regex::new(r#"(?i)<meta[^>]+name=["']cover["'][^>]+content=["']([^"']+)["']"#).unwrap()
    });
    let mc2 = META_COV_2.get_or_init(|| {
        Regex::new(r#"(?i)<meta[^>]+content=["']([^"']+)["'][^>]+name=["']cover["']"#).unwrap()
    });
    let cover_id = mc1
        .captures(&opf_text)
        .or_else(|| mc2.captures(&opf_text))
        .map(|c| c[1].to_string());

    let mut cover_href: Option<String> = None;

    if let Some(cid) = cover_id {
        let esc = regex::escape(&cid);
        let p1 = format!(r#"(?i)<item[^>]+id=["']{esc}["'][^>]+href=["']([^"']+)["']"#);
        let p2 = format!(r#"(?i)<item[^>]+href=["']([^"']+)["'][^>]+id=["']{esc}["']"#);
        if let Ok(r1) = Regex::new(&p1)
            && let Some(c) = r1.captures(&opf_text)
        {
            cover_href = Some(c[1].to_string());
        } else if let Ok(r2) = Regex::new(&p2)
            && let Some(c) = r2.captures(&opf_text)
        {
            cover_href = Some(c[1].to_string());
        }
    }

    if cover_href.is_none() {
        let pc1 = PROP_COV_1.get_or_init(|| {
            Regex::new(r#"(?i)<item[^>]+properties=["'][^"']*cover-image[^"']*["'][^>]+href=["']([^"']+)["']"#).unwrap()
        });
        let pc2 = PROP_COV_2.get_or_init(|| {
            Regex::new(r#"(?i)<item[^>]+href=["']([^"']+)["'][^>]+properties=["'][^"']*cover-image[^"']*["']"#).unwrap()
        });
        cover_href = pc1
            .captures(&opf_text)
            .or_else(|| pc2.captures(&opf_text))
            .map(|c| c[1].to_string());
    }

    if cover_href.is_none() {
        let item_re = ITEM_TAG_RE.get_or_init(|| Regex::new(r"(?i)<item\b([^>]+)>").unwrap());
        let href_re = HREF_RE.get_or_init(|| Regex::new(r#"(?i)href=["']([^"']+)["']"#).unwrap());
        for cap in item_re.captures_iter(&opf_text) {
            let attrs = &cap[1];
            let lower = attrs.to_lowercase();
            if lower.contains("cover") && lower.contains("image/")
                && let Some(h) = href_re.captures(attrs)
            {
                cover_href = Some(h[1].to_string());
                break;
            }
        }
    }

    if cover_href.is_none() {
        for name in &names {
            let base = name.rsplit('/').next().unwrap_or(name).to_lowercase();
            if matches!(
                base.as_str(),
                "cover.jpg" | "cover.jpeg" | "cover.png" | "cover.webp"
            ) {
                cover_href = Some(name.clone());
                opf_dir.clear();
                break;
            }
        }
    }

    let raw_href = cover_href?;
    let unquoted = percent_decode_str(&raw_href).decode_utf8_lossy().into_owned();
    let full_cover = normalize_posix_path(&opf_dir, &unquoted);

    let target = if names.iter().any(|n| n == &full_cover) {
        Some(full_cover)
    } else {
        names
            .iter()
            .find(|n| n.eq_ignore_ascii_case(&full_cover))
            .cloned()
    }?;

    let mut out = Vec::new();
    if let Ok(mut entry) = archive.by_name(&target)
        && entry.read_to_end(&mut out).is_ok()
    {
        return Some(out);
    }
    debug!("Failed reading EPUB cover entry {}", target);
    None
}

/// Renders a clean placeholder cover with dark slate theme, decorative spine, and accent bars.
fn create_fallback_cover(out_path: &Path, title: &str, book_type: &str) {
    let (w, h) = (400u32, 600u32);
    let mut img = RgbImage::from_pixel(w, h, Rgb([0x1e, 0x29, 0x3b]));

    // Decorative spine (#0f172a)
    for y in 0..h {
        for x in 0..20 {
            img.put_pixel(x, y, Rgb([0x0f, 0x17, 0x2a]));
        }
        // Subtle spine highlight
        img.put_pixel(20, y, Rgb([0x33, 0x41, 0x55]));
    }

    // Accent bar at top
    let accent = if book_type.starts_with("EPUB") {
        Rgb([0x10, 0xb9, 0x81])
    } else {
        Rgb([0x63, 0x66, 0xf1])
    };
    for y in 40..48 {
        for x in 40..120 {
            img.put_pixel(x, y, accent);
        }
    }

    // Draw title lines using built-in 5x7 bitmap font (scale 3 -> 15x21 px per char)
    let snippet: String = title.chars().take(60).collect();
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in snippet.split_whitespace() {
        if !cur.is_empty() && cur.len() + 1 + word.len() > 16 {
            lines.push(cur);
            cur = word.to_string();
        } else {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }

    for (idx, line) in lines.iter().take(5).enumerate() {
        draw_bitmap_text(&mut img, 40, 80 + (idx as u32) * 32, line, 3, Rgb([0xf8, 0xfa, 0xfc]));
    }

    draw_bitmap_text(
        &mut img,
        40,
        h - 60,
        &book_type.to_uppercase(),
        2,
        Rgb([0x94, 0xa3, 0xb8]),
    );

    let _ = img.save_with_format(out_path, ImageFormat::WebP);
}

fn draw_bitmap_text(img: &mut RgbImage, x0: u32, y0: u32, text: &str, scale: u32, color: Rgb<u8>) {
    let mut cx = x0;
    for ch in text.chars() {
        let glyph = ascii_glyph_5x7(ch.to_ascii_uppercase());
        for (row, &bits) in glyph.iter().enumerate() {
            for col in 0..5u32 {
                if (bits >> (4 - col)) & 1 == 1 {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let px = cx + col * scale + dx;
                            let py = y0 + (row as u32) * scale + dy;
                            if px < img.width() && py < img.height() {
                                img.put_pixel(px, py, color);
                            }
                        }
                    }
                }
            }
        }
        cx += 6 * scale;
        if cx + 6 * scale >= img.width() {
            break;
        }
    }
}

fn ascii_glyph_5x7(c: char) -> [u8; 7] {
    match c {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        _ => [0x00; 7],
    }
}
