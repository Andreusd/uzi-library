use crate::db::Database;
use crate::models::Book;
use crate::pdf;
use regex::Regex;
use scraper::{Html, Selector};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone, Default)]
pub struct ChapterText {
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct SurroundingContext {
    pub toc: Vec<String>,
    pub current_chapter: ChapterText,
    pub prev_chapter: ChapterText,
    pub next_chapter: ChapterText,
}

pub fn clean_html_to_text(html_bytes: &[u8]) -> String {
    let html_str = String::from_utf8_lossy(html_bytes);
    let doc = Html::parse_document(&html_str);
    let mut out = String::new();
    collect_clean_text(doc.root_element(), &mut out);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collect_clean_text(node: scraper::ElementRef<'_>, out: &mut String) {
    let tag = node.value().name().to_lowercase();
    if matches!(
        tag.as_str(),
        "script" | "style" | "nav" | "header" | "footer"
    ) {
        return;
    }
    for child in node.children() {
        match child.value() {
            scraper::node::Node::Text(t) => {
                out.push_str(t);
                out.push(' ');
            }
            scraper::node::Node::Element(_) => {
                if let Some(el) = scraper::ElementRef::wrap(child) {
                    collect_clean_text(el, out);
                }
            }
            _ => {}
        }
    }
}

pub fn extract_snippets(text: &str, query: &str, max_snippets: usize) -> Vec<String> {
    let mut snippets = Vec::new();
    if text.is_empty() || query.is_empty() {
        return snippets;
    }
    let pattern = format!("(?i){}", regex::escape(query));
    let Ok(re) = Regex::new(&pattern) else {
        return snippets;
    };

    for m in re.find_iter(text) {
        // Compute safe UTF-8 char-boundary start & end around match
        let m_start = m.start();
        let m_end = m.end();

        let mut start = m_start.saturating_sub(100);
        while start > 0 && !text.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = (m_end + 120).min(text.len());
        while end < text.len() && !text.is_char_boundary(end) {
            end += 1;
        }

        // Snap cleanly to whitespace
        if start > 0 {
            let mut probe_end = (start + 25).min(m_start);
            while probe_end < m_start && !text.is_char_boundary(probe_end) {
                probe_end += 1;
            }
            if let Some(rel) = text[start..probe_end].find(' ') {
                start += rel + 1;
            }
        }
        if end < text.len() {
            let mut probe_start = end.saturating_sub(25).max(m_end);
            while probe_start > m_end && !text.is_char_boundary(probe_start) {
                probe_start -= 1;
            }
            if let Some(rel) = text[probe_start..end].rfind(' ') {
                end = probe_start + rel;
            }
        }

        let snip = text[start..end].trim();
        let prefix = if start > 0 { "... " } else { "" };
        let suffix = if end < text.len() { " ..." } else { "" };
        snippets.push(format!("{prefix}{snip}{suffix}"));
        if snippets.len() >= max_snippets {
            break;
        }
    }
    snippets
}

struct ParsedEpubOpf {
    spine: Vec<String>,
    toc_hrefs: Vec<String>,
}

fn parse_epub_opf(opf_bytes: &[u8], opf_dir: &str) -> ParsedEpubOpf {
    let mut reader = quick_xml::Reader::from_reader(opf_bytes);
    reader.config_mut().trim_text(true);

    let mut manifest: HashMap<String, String> = HashMap::new();
    let mut spine_ids: Vec<String> = Vec::new();
    let mut toc_hrefs: Vec<String> = Vec::new();

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(quick_xml::events::Event::Start(e)) | Ok(quick_xml::events::Event::Empty(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
                if name == "item" {
                    let mut id = String::new();
                    let mut href = String::new();
                    let mut media_type = String::new();
                    let mut props = String::new();
                    for attr in e.attributes().flatten() {
                        let k = String::from_utf8_lossy(attr.key.as_ref()).to_lowercase();
                        let v = String::from_utf8_lossy(&attr.value).into_owned();
                        match k.as_str() {
                            "id" => id = v,
                            "href" => href = v,
                            "media-type" => media_type = v,
                            "properties" => props = v,
                            _ => {}
                        }
                    }
                    if !id.is_empty() && !href.is_empty() {
                        manifest.insert(id, href.clone());
                    }
                    if props.contains("nav") || media_type == "application/x-dtbncx+xml" {
                        let full = if opf_dir.is_empty() {
                            href
                        } else {
                            format!("{opf_dir}/{href}")
                        };
                        toc_hrefs.push(full);
                    }
                } else if name == "itemref" {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref().eq_ignore_ascii_case(b"idref") {
                            spine_ids.push(String::from_utf8_lossy(&attr.value).into_owned());
                        }
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    let spine = spine_ids
        .into_iter()
        .filter_map(|idref| {
            let href = manifest.get(&idref)?;
            Some(if opf_dir.is_empty() {
                href.clone()
            } else {
                format!("{opf_dir}/{href}")
            })
        })
        .collect();

    ParsedEpubOpf { spine, toc_hrefs }
}

fn find_opf_in_zip(archive: &mut zip::ZipArchive<fs::File>) -> Option<(String, String, Vec<u8>)> {
    static FULL_PATH_RE: OnceLock<Regex> = OnceLock::new();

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
    }
    if opf_path.is_empty() {
        return None;
    }
    let opf_dir = opf_path
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default();
    let mut opf_bytes = Vec::new();
    archive
        .by_name(&opf_path)
        .ok()?
        .read_to_end(&mut opf_bytes)
        .ok()?;
    Some((opf_path, opf_dir, opf_bytes))
}

pub struct BookContextExtractor {
    pub db: Arc<Database>,
}

impl BookContextExtractor {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn extract_epub_context(
        &self,
        epub_path: &Path,
        location_hint: Option<&str>,
        max_current_chars: usize,
        max_surrounding_chars: usize,
    ) -> SurroundingContext {
        let mut res = SurroundingContext::default();
        if !epub_path.is_file() {
            return res;
        }
        let Ok(file) = fs::File::open(epub_path) else {
            return res;
        };
        let Ok(mut archive) = zip::ZipArchive::new(file) else {
            return res;
        };
        let Some((_opf_path, opf_dir, opf_bytes)) = find_opf_in_zip(&mut archive) else {
            return res;
        };

        let parsed = parse_epub_opf(&opf_bytes, &opf_dir);

        // Extract TOC titles
        let mut toc_titles: Vec<String> = Vec::new();
        if let Ok(sel) = Selector::parse("a, navlabel") {
            for toc_path in &parsed.toc_hrefs {
                if let Ok(mut entry) = archive.by_name(toc_path) {
                    let mut raw = Vec::new();
                    if entry.read_to_end(&mut raw).is_ok() {
                        let doc = Html::parse_document(&String::from_utf8_lossy(&raw));
                        for el in doc.select(&sel) {
                            let txt = el.text().collect::<Vec<_>>().join(" ");
                            let clean = txt.split_whitespace().collect::<Vec<_>>().join(" ");
                            if !clean.is_empty() && !toc_titles.contains(&clean) {
                                toc_titles.push(clean);
                            }
                        }
                    }
                }
            }
        }
        toc_titles.truncate(35);
        res.toc = toc_titles;

        // Locate current chapter index
        let mut current_idx: Option<usize> = None;
        if let Some(loc) = location_hint {
            let clean_hint = loc
                .split('#')
                .next()
                .unwrap_or(loc)
                .split('?')
                .next()
                .unwrap_or(loc)
                .trim();
            if !clean_hint.is_empty() {
                for (idx, path) in parsed.spine.iter().enumerate() {
                    if path.contains(clean_hint) || path.ends_with(clean_hint) {
                        current_idx = Some(idx);
                        break;
                    }
                }
            }
            if current_idx.is_none() && loc.len() > 3 {
                let hint_lower = loc.to_lowercase();
                for (idx, path) in parsed.spine.iter().enumerate() {
                    if let Ok(mut entry) = archive.by_name(path) {
                        let mut raw = Vec::new();
                        if entry.read_to_end(&mut raw).is_ok()
                            && String::from_utf8_lossy(&raw)
                                .to_lowercase()
                                .contains(&hint_lower)
                        {
                            current_idx = Some(idx);
                            break;
                        }
                    }
                }
            }
        }
        if current_idx.is_none() && !parsed.spine.is_empty() {
            current_idx = Some(0);
        }

        if let Some(cidx) = current_idx {
            let cur_path = &parsed.spine[cidx];
            if let Ok(mut entry) = archive.by_name(cur_path) {
                let mut raw = Vec::new();
                if entry.read_to_end(&mut raw).is_ok() {
                    let cur_text = clean_html_to_text(&raw);
                    res.current_chapter = ChapterText {
                        title: Path::new(cur_path)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_string(),
                        text: cur_text.chars().take(max_current_chars).collect(),
                    };
                }
            }

            if cidx > 0 {
                let prev_path = &parsed.spine[cidx - 1];
                if let Ok(mut entry) = archive.by_name(prev_path) {
                    let mut raw = Vec::new();
                    if entry.read_to_end(&mut raw).is_ok() {
                        let prev_text = clean_html_to_text(&raw);
                        let char_count = prev_text.chars().count();
                        let sliced = if char_count > max_surrounding_chars {
                            prev_text
                                .chars()
                                .skip(char_count - max_surrounding_chars)
                                .collect()
                        } else {
                            prev_text
                        };
                        res.prev_chapter = ChapterText {
                            title: Path::new(prev_path)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("")
                                .to_string(),
                            text: sliced,
                        };
                    }
                }
            }

            if cidx + 1 < parsed.spine.len() {
                let next_path = &parsed.spine[cidx + 1];
                if let Ok(mut entry) = archive.by_name(next_path) {
                    let mut raw = Vec::new();
                    if entry.read_to_end(&mut raw).is_ok() {
                        let next_text = clean_html_to_text(&raw);
                        res.next_chapter = ChapterText {
                            title: Path::new(next_path)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("")
                                .to_string(),
                            text: next_text.chars().take(max_surrounding_chars).collect(),
                        };
                    }
                }
            }
        }

        res
    }

    pub fn extract_context_for_book(
        &self,
        book_id: &str,
        location: Option<&str>,
        page: Option<i64>,
    ) -> (Option<Book>, SurroundingContext) {
        let Some(book) = self.db.find_book(book_id, None) else {
            return (None, SurroundingContext::default());
        };

        let p = Path::new(&book.path);
        let surrounding = if book.format.eq_ignore_ascii_case("epub") {
            self.extract_epub_context(p, location, 4000, 1500)
        } else if book.format.eq_ignore_ascii_case("pdf") {
            let page_val = page
                .or_else(|| location.and_then(|l| l.parse::<i64>().ok()))
                .or(Some(1));
            let pdf_ctx = pdf::extract_pdf_context(p, page_val, 3500);
            SurroundingContext {
                toc: pdf_ctx.toc,
                current_chapter: ChapterText {
                    title: pdf_ctx.current_title,
                    text: pdf_ctx.current_text,
                },
                prev_chapter: ChapterText {
                    title: pdf_ctx.prev_title,
                    text: pdf_ctx.prev_text,
                },
                next_chapter: ChapterText {
                    title: pdf_ctx.next_title,
                    text: pdf_ctx.next_text,
                },
            }
        } else {
            SurroundingContext::default()
        };

        (Some(book), surrounding)
    }

    pub fn search_epub_text(
        &self,
        epub_path: &Path,
        query: &str,
        location_hint: Option<&str>,
        max_results: usize,
    ) -> Vec<Value> {
        static H12_RE: OnceLock<Regex> = OnceLock::new();
        let clean_q = query.trim();
        if !epub_path.is_file() || clean_q.is_empty() {
            return Vec::new();
        }
        let Ok(file) = fs::File::open(epub_path) else {
            return Vec::new();
        };
        let Ok(mut archive) = zip::ZipArchive::new(file) else {
            return Vec::new();
        };
        let Some((_opf_path, opf_dir, opf_bytes)) = find_opf_in_zip(&mut archive) else {
            return Vec::new();
        };

        let parsed = parse_epub_opf(&opf_bytes, &opf_dir);

        // Build href -> friendly title map from TOC
        let mut href_to_title: HashMap<String, String> = HashMap::new();
        if let (Ok(a_sel), Ok(np_sel), Ok(lbl_sel), Ok(cnt_sel)) = (
            Selector::parse("a"),
            Selector::parse("navpoint"),
            Selector::parse("navlabel"),
            Selector::parse("content"),
        ) {
            for toc_path in &parsed.toc_hrefs {
                if let Ok(mut entry) = archive.by_name(toc_path) {
                    let mut raw = Vec::new();
                    if entry.read_to_end(&mut raw).is_ok() {
                        let doc = Html::parse_document(&String::from_utf8_lossy(&raw));
                        for a in doc.select(&a_sel) {
                            if let Some(h) = a.value().attr("href") {
                                let t = a
                                    .text()
                                    .collect::<Vec<_>>()
                                    .join(" ")
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                if !t.is_empty() {
                                    let base_h = h.split('#').next().unwrap_or(h).to_string();
                                    let file_h = Path::new(&base_h)
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(&base_h)
                                        .to_string();
                                    href_to_title.insert(base_h, t.clone());
                                    href_to_title.insert(file_h, t);
                                }
                            }
                        }
                        for np in doc.select(&np_sel) {
                            if let (Some(lbl), Some(cnt)) =
                                (np.select(&lbl_sel).next(), np.select(&cnt_sel).next())
                                && let Some(src) = cnt.value().attr("src")
                            {
                                let t = lbl
                                    .text()
                                    .collect::<Vec<_>>()
                                    .join(" ")
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                if !t.is_empty() {
                                    let base_s = src.split('#').next().unwrap_or(src).to_string();
                                    let file_s = Path::new(&base_s)
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(&base_s)
                                        .to_string();
                                    href_to_title.insert(base_s, t.clone());
                                    href_to_title.insert(file_s, t);
                                }
                            }
                        }
                    }
                }
            }
        }

        // Anti-spoiler cutoff
        let mut current_idx: Option<usize> = None;
        if let Some(loc) = location_hint {
            let clean_hint = loc
                .split('#')
                .next()
                .unwrap_or(loc)
                .split('?')
                .next()
                .unwrap_or(loc)
                .trim();
            let clean_base = Path::new(clean_hint)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(clean_hint);
            for (idx, path) in parsed.spine.iter().enumerate() {
                let pb = Path::new(path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(path);
                if (!clean_hint.is_empty() && (path.contains(clean_hint) || path.ends_with(clean_hint)))
                    || pb == clean_base
                {
                    current_idx = Some(idx);
                    break;
                }
            }
        }

        let cutoff = current_idx
            .map(|i| (i + 1).min(parsed.spine.len()))
            .unwrap_or(parsed.spine.len());

        let mut results = Vec::new();
        let h_re = H12_RE
            .get_or_init(|| Regex::new(r"(?is)<h[1-2][^>]*>(.*?)</h[1-2]>").unwrap());

        for path in &parsed.spine[..cutoff] {
            let Ok(mut entry) = archive.by_name(path) else {
                continue;
            };
            let mut raw = Vec::new();
            if entry.read_to_end(&mut raw).is_err() {
                continue;
            }
            let text = clean_html_to_text(&raw);
            if text.is_empty() {
                continue;
            }
            let snippets = extract_snippets(&text, clean_q, 2);
            if snippets.is_empty() {
                continue;
            }

            let base_name = Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(path);
            let mut title = href_to_title
                .get(base_name)
                .or_else(|| href_to_title.get(path))
                .cloned();

            if title.is_none() {
                let sample_len = raw.len().min(1500);
                let sample = String::from_utf8_lossy(&raw[..sample_len]);
                if let Some(caps) = h_re.captures(&sample) {
                    let t = clean_html_to_text(caps[1].as_bytes());
                    if !t.is_empty() && t.len() < 60 {
                        title = Some(t);
                    }
                }
            }
            let final_title = title.unwrap_or_else(|| {
                let stem = Path::new(base_name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(base_name);
                stem.replace(['_', '-'], " ")
            });

            for snip in snippets {
                results.push(json!({
                    "chapter": final_title,
                    "location": path,
                    "snippet": snip,
                }));
                if results.len() >= max_results {
                    return results;
                }
            }
        }

        results
    }

    pub fn search_book_text(
        &self,
        book_id: &str,
        query: &str,
        location_hint: Option<&str>,
        page_hint: Option<i64>,
        max_results: usize,
    ) -> Vec<Value> {
        let q = query.trim();
        if book_id.is_empty() || q.is_empty() {
            return Vec::new();
        }
        let Some(book) = self.db.find_book(book_id, None) else {
            return Vec::new();
        };
        let p = Path::new(&book.path);
        if book.format.eq_ignore_ascii_case("epub") {
            self.search_epub_text(p, q, location_hint, max_results)
        } else if book.format.eq_ignore_ascii_case("pdf") {
            let pv = page_hint.or_else(|| location_hint.and_then(|l| l.parse::<i64>().ok()));
            pdf::search_pdf_text(p, q, pv, max_results, extract_snippets)
        } else {
            Vec::new()
        }
    }
}
