use crate::models::{Book, ReadingProgress, UserProfile};
use crate::state::{AppState, extract_request_user, parse_cookies};
use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use html_escape::encode_double_quoted_attribute as esc_attr;
use html_escape::encode_text as esc;
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize, Default)]
pub struct LegacyQuery {
    pub shelf: Option<String>,
    pub q: Option<String>,
    pub sort: Option<String>,
    pub library_id: Option<String>,
    pub user: Option<String>,
    pub pin_err: Option<String>,
}

pub fn router() -> Router<AppState> {
    Router::new().route("/legacy", get(get_legacy_view))
}

fn format_legacy_size(size_bytes: i64) -> String {
    if size_bytes <= 0 {
        return String::new();
    }
    if size_bytes < 1024 * 1024 {
        format!("{:.0} KB", size_bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", size_bytes as f64 / (1024.0 * 1024.0))
    }
}

async fn get_legacy_view(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LegacyQuery>,
) -> Response {
    if !crate::routes::auth::is_request_authenticated(&state, &headers) {
        return Html(crate::routes::auth::render_legacy_pin_page(
            q.pin_err.as_deref(),
        ))
        .into_response();
    }

    let cookies = parse_cookies(&headers);
    let libraries = state.scanner.get_libraries();

    let mut active_lib_id = q
        .library_id
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| cookies.get("uzi_library").cloned().filter(|s| !s.is_empty()))
        .or_else(|| {
            let aid = state.scanner.get_active_library_id();
            if aid.is_empty() { None } else { Some(aid) }
        })
        .or_else(|| libraries.first().map(|l| l.id.clone()))
        .unwrap_or_else(|| "default".to_string());

    if !libraries.is_empty() && !libraries.iter().any(|l| l.id == active_lib_id) {
        active_lib_id = libraries[0].id.clone();
    }

    let mut library_options_html = String::new();
    for l in &libraries {
        let is_sel = if l.id == active_lib_id { "selected" } else { "" };
        library_options_html.push_str(&format!(
            r#"<option value="{}" {}>{}</option>"#,
            esc_attr(&l.id),
            is_sel,
            esc(&l.name)
        ));
    }

    let folders = state.scanner.get_folders(Some(&active_lib_id), false);
    let all_books = state.scanner.get_books(None, Some(&active_lib_id), false);

    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let is_android = ua.contains("android");
    let is_ios = ua.contains("ipad")
        || ua.contains("iphone")
        || ua.contains("ipod")
        || (ua.contains("os x") && ua.contains("mobile"));

    let active_user = extract_request_user(&headers, q.user.as_deref());
    let user_slug = state.db.ensure_user(&active_user);

    let mut available_users: Vec<UserProfile> =
        state.db.get_users().into_iter().map(Into::into).collect();
    if available_users.is_empty() {
        available_users.push(UserProfile {
            username: "default".into(),
            slug: "default".into(),
            created_at: String::new(),
            last_active: String::new(),
        });
    }

    let mut user_options_html = String::new();
    for u in &available_users {
        let is_sel = if u.slug.eq_ignore_ascii_case(&active_user)
            || u.username.eq_ignore_ascii_case(&active_user)
        {
            "selected"
        } else {
            ""
        };
        user_options_html.push_str(&format!(
            r#"<option value="{}" {}>{}</option>"#,
            esc_attr(&u.slug),
            is_sel,
            esc(&u.username)
        ));
    }

    let all_progress = state.db.get_all_progress(&user_slug);
    let fav_ids: HashSet<String> = state.db.get_favorite_ids(&user_slug).into_iter().collect();

    let query_str = q.q.as_deref().unwrap_or("").trim().to_lowercase();
    let selected_shelf = q.shelf.as_deref().unwrap_or("").trim();

    let mut books: Vec<(&Book, Option<&ReadingProgress>, bool, bool)> = Vec::new();
    let mut continue_count = 0usize;
    let mut completed_count = 0usize;
    let mut fav_count = 0usize;

    for b in &all_books {
        let prog = all_progress.get(&b.id);
        let is_fav = fav_ids.contains(&b.id);
        if is_fav {
            fav_count += 1;
        }
        let is_completed = prog
            .map(|p| p.status == "completed" || p.percent >= 100.0)
            .unwrap_or(false);
        let is_in_progress = !is_completed
            && prog
                .map(|p| {
                    p.status != "not_started"
                        && (p.page > 1
                            || p.cfi.as_deref().map(|s| !s.is_empty()).unwrap_or(false)
                            || p.percent > 0.0)
                })
                .unwrap_or(false);

        if is_in_progress {
            continue_count += 1;
        }
        if is_completed {
            completed_count += 1;
        }

        if selected_shelf == "__favorites__" && !is_fav {
            continue;
        } else if selected_shelf == "__continue__" && !is_in_progress {
            continue;
        } else if selected_shelf == "__completed__" && !is_completed {
            continue;
        } else if !selected_shelf.is_empty()
            && !matches!(
                selected_shelf,
                "__favorites__" | "__continue__" | "__completed__"
            )
            && b.folder != selected_shelf
            && b.shelf != selected_shelf
        {
            continue;
        }

        if !query_str.is_empty()
            && !b.title.to_lowercase().contains(&query_str)
            && !b.author.to_lowercase().contains(&query_str)
            && !b.filename.to_lowercase().contains(&query_str)
        {
            continue;
        }

        books.push((b, prog, is_completed, is_in_progress));
    }

    let sort_key = q.sort.as_deref().unwrap_or("title_asc").to_lowercase();
    match sort_key.as_str() {
        "title_desc" => books.sort_by(|a, b| b.0.title.to_lowercase().cmp(&a.0.title.to_lowercase())),
        "size_desc" => books.sort_by(|a, b| b.0.size_bytes.cmp(&a.0.size_bytes)),
        "recent" => books.sort_by(|a, b| {
            let ua = a.1.and_then(|p| p.updated_at.as_deref()).unwrap_or("");
            let ub = b.1.and_then(|p| p.updated_at.as_deref()).unwrap_or("");
            ub.cmp(ua)
        }),
        _ => books.sort_by(|a, b| a.0.title.to_lowercase().cmp(&b.0.title.to_lowercase())),
    }

    let u_esc = esc_attr(&active_user);
    let l_esc = esc_attr(&active_lib_id);
    let s_esc = esc_attr(&sort_key);

    let mut pills_html = format!(
        r#"<a href="/legacy?sort={s_esc}&user={u_esc}&library_id={l_esc}" class="shelf-pill {}">All Books ({})</a>
           <a href="/legacy?shelf=__continue__&sort={s_esc}&user={u_esc}&library_id={l_esc}" class="shelf-pill {}">Continue ({continue_count})</a>
           <a href="/legacy?shelf=__completed__&sort={s_esc}&user={u_esc}&library_id={l_esc}" class="shelf-pill {}">Completed ({completed_count})</a>
           <a href="/legacy?shelf=__favorites__&sort={s_esc}&user={u_esc}&library_id={l_esc}" class="shelf-pill {}">Favorites ({fav_count})</a>"#,
        if selected_shelf.is_empty() { "active" } else { "" },
        all_books.len(),
        if selected_shelf == "__continue__" { "active" } else { "" },
        if selected_shelf == "__completed__" { "active" } else { "" },
        if selected_shelf == "__favorites__" { "active" } else { "" },
    );

    for f in &folders {
        let f_name = if !f.custom_name.is_empty() {
            &f.custom_name
        } else {
            &f.name
        };
        let f_active = if selected_shelf == f.id || selected_shelf == f.name {
            "active"
        } else {
            ""
        };
        pills_html.push_str(&format!(
            r#"<a href="/legacy?shelf={}&sort={s_esc}&user={u_esc}&library_id={l_esc}" class="shelf-pill {f_active}">{} ({})</a>"#,
            esc_attr(&f.id),
            esc(f_name),
            f.book_count
        ));
    }

    let mut cards_html = String::new();
    for (b, prog, is_completed, is_in_progress) in &books {
        let bid = &b.id;
        let btitle_raw = if !b.title.is_empty() { &b.title } else { &b.filename };
        let btitle = esc(btitle_raw);
        let btitle_low_owned = btitle_raw.to_lowercase();
        let btitle_lower = esc_attr(&btitle_low_owned);
        let bauthor = esc(&b.author);
        let bauthor_low_owned = b.author.to_lowercase();
        let bauthor_lower = esc_attr(&bauthor_low_owned);
        let bsize = format_legacy_size(b.size_bytes);
        let is_epub = b.format == "epub" || b.path.to_lowercase().ends_with(".epub");
        let (fmt_badge, fmt_class, read_url, read_btn_label) = if is_epub {
            let lbl = if is_ios {
                "📖 Open in iBooks"
            } else if is_android {
                "📖 Open in E-Reader"
            } else {
                "📖 Open EPUB"
            };
            ("EPUB", "badge-epub", format!("/api/epub/{bid}.epub"), lbl)
        } else {
            ("PDF", "badge-pdf", format!("/api/pdf/{bid}"), "📖 Read PDF")
        };
        let download_url = format!("/api/book-file/{bid}");

        let prog_html = if *is_completed {
            r#"<div class="progress-box"><div class="progress-track"><div class="progress-fill" style="width: 100%; background-color: #10b981;"></div></div><div class="progress-label" style="color: #34d399;">✓ Completed</div></div>"#.to_string()
        } else if *is_in_progress {
            let p = prog.unwrap();
            let pct_val = (p.percent.clamp(0.0, 100.0) * 10.0).round() / 10.0;
            let p_text = if p.total_pages > 0 {
                format!("Page {} / {} ({pct_val}%)", p.page, p.total_pages)
            } else {
                format!("Page {} ({pct_val}%)", p.page)
            };
            format!(
                r#"<div class="progress-box"><div class="progress-track"><div class="progress-fill" style="width: {pct_val}%;"></div></div><div class="progress-label">{p_text}</div></div>"#
            )
        } else {
            String::new()
        };

        let author_html = if !b.author.is_empty() {
            format!(r#"<div class="book-author">{bauthor}</div>"#)
        } else {
            String::new()
        };
        let size_html = if !bsize.is_empty() {
            format!(r#"<span class="book-size">{bsize}</span>"#)
        } else {
            String::new()
        };

        cards_html.push_str(&format!(
            r#"<div class="book-card" data-title="{btitle_lower}" data-author="{bauthor_lower}">
                <div class="cover-wrapper">
                    <a href="{read_url}" target="_blank">
                        <img src="/api/cover/{bid}?format=jpg" alt="{btitle}" class="book-cover" onerror="this.style.display='none';" />
                    </a>
                    <span class="badge {fmt_class}">{fmt_badge}</span>
                </div>
                <div class="book-info">
                    <div class="book-title" title="{btitle}">{btitle}</div>
                    {author_html}
                    <div class="book-meta">{size_html}</div>
                    {prog_html}
                    <div class="book-actions">
                        <a href="{read_url}" target="_blank" class="btn btn-primary">{read_btn_label}</a>
                        <a href="{download_url}" download="{}" class="btn btn-secondary">⬇ Download</a>
                    </div>
                </div>
            </div>"#,
            esc_attr(&b.filename)
        ));
    }

    let books_content = if cards_html.is_empty() {
        r#"<div class="empty-msg">No books found in this selection.</div>"#.to_string()
    } else {
        cards_html
    };

    let q_val = esc_attr(q.q.as_deref().unwrap_or(""));
    let shelf_val = esc_attr(selected_shelf);

    let html_page = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no, viewport-fit=cover">
    <title>Uzi Library - Legacy Mode</title>
    <style>
        * {{ -webkit-box-sizing: border-box; box-sizing: border-box; }}
        html, body {{ margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; position: fixed; top: 0; left: 0; right: 0; bottom: 0; background-color: #121214; color: #e1e1e6; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif; -webkit-text-size-adjust: 100%; overscroll-behavior: none; }}
        .app-shell {{ display: -webkit-box; display: -webkit-flex; display: flex; -webkit-box-orient: vertical; -webkit-flex-direction: column; flex-direction: column; width: 100%; height: 100%; overflow: hidden; }}
        header {{ -webkit-box-flex: 0; -webkit-flex: 0 0 auto; flex: 0 0 auto; background-color: #1a1a1e; border-bottom: 1px solid #2a2a30; padding: 12px 16px; z-index: 100; width: 100%; max-width: 100%; overflow-x: hidden; }}
        .main-scroll {{ -webkit-box-flex: 1; -webkit-flex: 1 1 auto; flex: 1 1 auto; overflow-y: auto; overflow-x: hidden; -webkit-overflow-scrolling: touch; position: relative; height: 100%; overscroll-behavior: none; }}
        .header-top {{ display: -webkit-box; display: -webkit-flex; display: flex; -webkit-box-pack: justify; -webkit-justify-content: space-between; justify-content: space-between; -webkit-box-align: center; -webkit-align-items: center; align-items: center; -webkit-flex-wrap: wrap; flex-wrap: wrap; gap: 8px; margin-bottom: 10px; }}
        .brand {{ font-size: 20px; font-weight: 700; color: #ffffff; text-decoration: none; display: -webkit-box; display: flex; -webkit-box-align: center; align-items: center; }}
        .brand-sub {{ font-size: 11px; background-color: #3b3b44; color: #a1a1aa; padding: 2px 6px; border-radius: 4px; margin-left: 8px; font-weight: 600; letter-spacing: 0.5px; }}
        .brand-and-selectors {{ display: -webkit-box; display: -webkit-flex; display: flex; -webkit-flex-wrap: wrap; flex-wrap: wrap; -webkit-box-align: center; -webkit-align-items: center; align-items: center; gap: 10px; }}
        .selectors-group {{ display: -webkit-box; display: -webkit-flex; display: flex; -webkit-flex-wrap: wrap; flex-wrap: wrap; -webkit-box-align: center; -webkit-align-items: center; align-items: center; gap: 8px; }}
        .selector-form, .profile-form {{ display: -webkit-box; display: -webkit-flex; display: flex; -webkit-box-align: center; -webkit-align-items: center; align-items: center; background-color: #24242a; border: 1px solid #363640; border-radius: 6px; padding: 2px 8px; }}
        .selector-icon, .profile-icon {{ font-size: 13px; margin-right: 4px; }}
        .selector-select, .profile-select {{ background: transparent; color: #ffffff; font-size: 13px; font-weight: 600; border: none; outline: none; cursor: pointer; padding: 2px 0; -webkit-appearance: menulist; max-width: 170px; }}
        .modern-link {{ color: #818cf8; font-size: 13px; text-decoration: none; padding: 6px 10px; border: 1px solid #4338ca; border-radius: 6px; background-color: rgba(99, 102, 241, 0.1); }}
        .search-row {{ display: -webkit-box; display: -webkit-flex; display: flex; gap: 8px; margin-bottom: 8px; }}
        .search-input {{ -webkit-box-flex: 1; -webkit-flex: 1; flex: 1; background-color: #24242a; border: 1px solid #363640; color: #ffffff; font-size: 16px; padding: 8px 12px; border-radius: 6px; outline: none; }}
        .search-btn {{ background-color: #4f46e5; color: #ffffff; border: none; border-radius: 6px; padding: 8px 14px; font-size: 14px; font-weight: 600; cursor: pointer; }}
        .shelves-container {{ overflow-x: auto; -webkit-overflow-scrolling: touch; white-space: nowrap; padding-bottom: 6px; margin-top: 4px; max-width: 100%; overscroll-behavior-x: contain; }}
        .shelf-pill {{ display: inline-block; background-color: #24242a; color: #a1a1aa; text-decoration: none; font-size: 13px; font-weight: 500; padding: 5px 12px; border-radius: 16px; margin-right: 6px; border: 1px solid #32323a; }}
        .shelf-pill.active {{ background-color: #4f46e5; color: #ffffff; border-color: #6366f1; }}
        .container {{ max-width: 1200px; margin: 0 auto; padding: 16px; width: 100%; overflow-x: hidden; }}
        .books-grid {{ display: -webkit-box; display: -webkit-flex; display: flex; -webkit-flex-wrap: wrap; flex-wrap: wrap; margin: -8px; }}
        .book-card {{ width: 50%; padding: 8px; display: -webkit-box; display: -webkit-flex; display: flex; -webkit-box-orient: vertical; -webkit-flex-direction: column; flex-direction: column; }}
        @media (min-width: 600px) {{ .book-card {{ width: 33.333%; }} }}
        @media (min-width: 900px) {{ .book-card {{ width: 25%; }} }}
        .cover-wrapper {{ position: relative; background-color: #1a1a1e; border-radius: 8px 8px 0 0; overflow: hidden; text-align: center; min-height: 180px; display: -webkit-box; display: flex; -webkit-box-align: center; align-items: center; -webkit-box-pack: center; justify-content: center; border: 1px solid #2a2a30; border-bottom: none; }}
        .book-cover {{ width: 100%; max-height: 240px; display: block; object-fit: cover; background-color: #1e1e24; }}
        .badge {{ position: absolute; top: 8px; right: 8px; font-size: 10px; font-weight: 700; padding: 2px 6px; border-radius: 4px; letter-spacing: 0.5px; color: #ffffff; }}
        .badge-pdf {{ background-color: #dc2626; }}
        .badge-epub {{ background-color: #059669; }}
        .book-info {{ background-color: #1e1e24; border: 1px solid #2a2a30; border-radius: 0 0 8px 8px; padding: 12px; -webkit-box-flex: 1; -webkit-flex: 1; flex: 1; display: -webkit-box; display: -webkit-flex; display: flex; -webkit-box-orient: vertical; -webkit-flex-direction: column; flex-direction: column; -webkit-box-pack: justify; -webkit-justify-content: space-between; justify-content: space-between; }}
        .book-title {{ font-size: 14px; font-weight: 600; color: #ffffff; margin-bottom: 4px; line-height: 1.3; max-height: 2.6em; overflow: hidden; text-overflow: ellipsis; display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; }}
        .book-author {{ font-size: 12px; color: #a1a1aa; margin-bottom: 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }}
        .book-meta {{ font-size: 11px; color: #71717a; margin-bottom: 8px; }}
        .progress-box {{ margin-bottom: 10px; }}
        .progress-track {{ background-color: #2a2a32; height: 4px; border-radius: 2px; overflow: hidden; margin-bottom: 4px; }}
        .progress-fill {{ background-color: #6366f1; height: 100%; }}
        .progress-label {{ font-size: 10px; color: #818cf8; font-weight: 500; }}
        .book-actions {{ display: -webkit-box; display: -webkit-flex; display: flex; -webkit-box-orient: vertical; -webkit-flex-direction: column; flex-direction: column; gap: 6px; margin-top: 6px; }}
        .btn {{ display: block; text-align: center; text-decoration: none; padding: 8px 10px; border-radius: 6px; font-size: 12px; font-weight: 600; min-height: 34px; line-height: 18px; -webkit-tap-highlight-color: transparent; }}
        .btn-primary {{ background-color: #4f46e5; color: #ffffff; }}
        .btn-secondary {{ background-color: #2a2a32; color: #d4d4d8; border: 1px solid #3a3a44; }}
        .empty-msg {{ text-align: center; padding: 40px 16px; color: #71717a; font-size: 15px; width: 100%; }}
    </style>
</head>
<body>
    <div class="app-shell">
        <header>
            <div class="header-top">
                <div class="brand-and-selectors">
                    <a href="/legacy?user={u_esc}&library_id={l_esc}" class="brand">
                        📚 Uzi Library
                        <span class="brand-sub">LEGACY</span>
                    </a>
                    <div class="selectors-group">
                        <form method="GET" action="/legacy" class="selector-form">
                            <input type="hidden" name="user" value="{u_esc}" />
                            <input type="hidden" name="sort" value="{s_esc}" />
                            <span class="selector-icon">📖</span>
                            <select name="library_id" class="selector-select" onchange="this.form.submit()">
                                {library_options_html}
                            </select>
                        </form>
                        <form method="GET" action="/legacy" class="selector-form">
                            <input type="hidden" name="library_id" value="{l_esc}" />
                            <input type="hidden" name="shelf" value="{shelf_val}" />
                            <input type="hidden" name="sort" value="{s_esc}" />
                            <input type="hidden" name="q" value="{q_val}" />
                            <span class="selector-icon">👤</span>
                            <select name="user" class="selector-select" onchange="this.form.submit()">
                                {user_options_html}
                            </select>
                        </form>
                    </div>
                </div>
                <a href="/" class="modern-link">Switch to Modern View →</a>
            </div>
            <form method="GET" action="/legacy" class="search-row" id="search-form">
                <input type="hidden" name="user" value="{u_esc}" />
                <input type="hidden" name="library_id" value="{l_esc}" />
                <input type="hidden" name="shelf" value="{shelf_val}" />
                <input type="hidden" name="sort" value="{s_esc}" />
                <input type="text" name="q" id="search-input" class="search-input" placeholder="Search books by title or author..." value="{q_val}" autocomplete="off" />
                <button type="submit" class="search-btn">Search</button>
            </form>
            <div class="shelves-container">
                {pills_html}
            </div>
        </header>
        <div class="main-scroll" id="main-scroll">
            <div class="container">
                <div class="books-grid" id="books-grid">
                    {books_content}
                </div>
            </div>
        </div>
    </div>
    <script>
        (function() {{
            var searchInput = document.getElementById('search-input');
            var cards = document.getElementsByClassName('book-card');
            if (!searchInput || !cards.length) return;
            function filterCards() {{
                var term = searchInput.value.toLowerCase().replace(/^\s+|\s+$/g, '');
                for (var i = 0; i < cards.length; i++) {{
                    var card = cards[i];
                    var title = card.getAttribute('data-title') || '';
                    var author = card.getAttribute('data-author') || '';
                    card.style.display = (!term || title.indexOf(term) !== -1 || author.indexOf(term) !== -1) ? '' : 'none';
                }}
            }}
            if (searchInput.addEventListener) searchInput.addEventListener('input', filterCards, false);
            else if (searchInput.attachEvent) searchInput.attachEvent('onkeyup', filterCards);
        }})();
        (function() {{
            var scrollEl = document.getElementById('main-scroll');
            if (!scrollEl) return;
            var lastTouchY = 0;
            scrollEl.addEventListener('touchstart', function(e) {{
                if (e.touches && e.touches.length === 1) {{
                    lastTouchY = e.touches[0].clientY;
                    if (scrollEl.scrollTop === 0) scrollEl.scrollTop = 1;
                    else if (scrollEl.scrollTop + scrollEl.offsetHeight >= scrollEl.scrollHeight) scrollEl.scrollTop = scrollEl.scrollHeight - scrollEl.offsetHeight - 1;
                }}
            }}, false);
            scrollEl.addEventListener('touchmove', function(e) {{
                if (e.touches && e.touches.length === 1) {{
                    var currentY = e.touches[0].clientY;
                    var deltaY = currentY - lastTouchY;
                    lastTouchY = currentY;
                    if ((scrollEl.scrollTop <= 1 && deltaY > 0) || (scrollEl.scrollTop + scrollEl.offsetHeight >= scrollEl.scrollHeight - 1 && deltaY < 0)) {{
                        if (e.preventDefault) e.preventDefault();
                    }}
                }}
            }}, false);
        }})();
    </script>
</body>
</html>"#
    );

    let mut resp = Html(html_page).into_response();
    let cookie_user = format!(
        "uzi_user={}; Max-Age=31536000; Path=/; SameSite=Lax",
        active_user.replace([';', '\r', '\n'], "")
    );
    let cookie_lib = format!(
        "uzi_library={}; Max-Age=31536000; Path=/; SameSite=Lax",
        active_lib_id.replace([';', '\r', '\n'], "")
    );
    if let Ok(v) = HeaderValue::from_str(&cookie_user) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    if let Ok(v) = HeaderValue::from_str(&cookie_lib) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    resp
}
