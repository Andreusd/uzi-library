use crate::db::Database;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const WIKTIONARY_AGENT: &str =
    "UziLibrary/1.0 (https://github.com/Andreusd/uzi-library; contact@uzilibrary.local)";

pub fn clean_html(raw_html: &str) -> String {
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    static WS_RE: OnceLock<Regex> = OnceLock::new();
    if raw_html.is_empty() {
        return String::new();
    }
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"<[^>]+>").unwrap());
    let ws_re = WS_RE.get_or_init(|| Regex::new(r"\s+").unwrap());
    let stripped = tag_re.replace_all(raw_html, "");
    let decoded = html_escape::decode_html_entities(&stripped);
    ws_re.replace_all(&decoded, " ").trim().to_string()
}

pub fn sanitize_word(raw_word: &str) -> String {
    static TRIM_RE: OnceLock<Regex> = OnceLock::new();
    let trimmed = raw_word.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let re = TRIM_RE
        .get_or_init(|| Regex::new(r"^[^\w\u{00C0}-\u{017F}]+|[^\w\u{00C0}-\u{017F}]+$").unwrap());
    re.replace_all(trimmed, "").to_lowercase()
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

pub struct LookupManager {
    pub db: Arc<Database>,
    pub client: reqwest::Client,
}

impl LookupManager {
    pub fn new(db: Arc<Database>, client: reqwest::Client) -> Self {
        Self { db, client }
    }

    pub async fn define_word(&self, word: &str, lang: &str) -> Value {
        let clean = sanitize_word(word);
        if clean.is_empty() {
            return json!({ "error": "empty_word", "word": word, "entries": [] });
        }

        let cache_key = format!("{}:{}", lang.to_lowercase(), clean);
        if let Some(cached) = self.db.get_lookup("definition", &cache_key) {
            return cached;
        }

        let result = self.fetch_definition(&clean, lang).await;
        if result
            .get("entries")
            .and_then(|e| e.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false)
        {
            self.db.set_lookup("definition", &cache_key, &result);
        }
        result
    }

    async fn fetch_definition(&self, word: &str, lang: &str) -> Value {
        let enc_word = utf8_percent_encode(word, NON_ALPHANUMERIC).to_string();

        // 1. Wiktionary REST API
        let wikt_url = format!("https://en.wiktionary.org/api/rest_v1/page/definition/{enc_word}");
        if let Ok(resp) = self
            .client
            .get(&wikt_url)
            .header("User-Agent", WIKTIONARY_AGENT)
            .timeout(Duration::from_secs(6))
            .send()
            .await
            && resp.status().is_success()
            && let Ok(Value::Object(raw_map)) = resp.json::<Value>().await
        {
            let lang_low = lang.to_lowercase();
            let target_key = if raw_map.contains_key(&lang_low) {
                Some(lang_low)
            } else if raw_map.contains_key("en") {
                Some("en".to_string())
            } else {
                raw_map.keys().next().cloned()
            };

            let mut entries = Vec::new();
            if let Some(tk) = target_key
                && let Some(sections) = raw_map.get(&tk).and_then(|v| v.as_array())
            {
                for sec in sections {
                    let pos = capitalize(
                        sec.get("partOfSpeech")
                            .and_then(|v| v.as_str())
                            .unwrap_or("General"),
                    );
                    let mut defs: Vec<String> = Vec::new();
                    let mut examples: Vec<String> = Vec::new();
                    if let Some(def_arr) = sec.get("definitions").and_then(|v| v.as_array()) {
                        for d in def_arr {
                            if let Some(raw_d) = d.get("definition").and_then(|v| v.as_str()) {
                                let cd = clean_html(raw_d);
                                if !cd.is_empty() && !defs.contains(&cd) {
                                    defs.push(cd);
                                }
                            }
                            if let Some(ex_arr) = d.get("examples").and_then(|v| v.as_array()) {
                                for ex in ex_arr {
                                    let raw_ex = ex
                                        .as_str()
                                        .or_else(|| ex.get("example").and_then(|v| v.as_str()))
                                        .unwrap_or("");
                                    let ce = clean_html(raw_ex);
                                    if !ce.is_empty() && !examples.contains(&ce) {
                                        examples.push(ce);
                                    }
                                }
                            }
                        }
                    }
                    if !defs.is_empty() {
                        defs.truncate(4);
                        examples.truncate(2);
                        entries.push(json!({
                            "partOfSpeech": pos,
                            "definitions": defs,
                            "examples": examples
                        }));
                    }
                }
            }
            if !entries.is_empty() {
                return json!({
                    "word": word,
                    "language": lang,
                    "entries": entries,
                    "source": "Wiktionary"
                });
            }
        }

        // 2. Free Dictionary API
        let dict_url = format!("https://api.dictionaryapi.dev/api/v2/entries/en/{enc_word}");
        if let Ok(resp) = self
            .client
            .get(&dict_url)
            .header("User-Agent", USER_AGENT)
            .timeout(Duration::from_secs(6))
            .send()
            .await
            && resp.status().is_success()
            && let Ok(Value::Array(arr)) = resp.json::<Value>().await
            && let Some(entry) = arr.first()
        {
            let phonetic = entry.get("phonetic").and_then(|v| v.as_str()).unwrap_or("");
            let mut entries = Vec::new();
            if let Some(meanings) = entry.get("meanings").and_then(|v| v.as_array()) {
                for m in meanings {
                    let pos = capitalize(
                        m.get("partOfSpeech")
                            .and_then(|v| v.as_str())
                            .unwrap_or("General"),
                    );
                    let mut defs: Vec<String> = Vec::new();
                    let mut examples: Vec<String> = Vec::new();
                    if let Some(def_arr) = m.get("definitions").and_then(|v| v.as_array()) {
                        for d in def_arr {
                            if let Some(dt) = d.get("definition").and_then(|v| v.as_str())
                                && !dt.is_empty()
                                && !defs.iter().any(|x| x == dt)
                            {
                                defs.push(dt.to_string());
                            }
                            if let Some(ex) = d.get("example").and_then(|v| v.as_str())
                                && !ex.is_empty()
                                && !examples.iter().any(|x| x == ex)
                            {
                                examples.push(ex.to_string());
                            }
                        }
                    }
                    if !defs.is_empty() {
                        defs.truncate(4);
                        examples.truncate(2);
                        entries.push(json!({
                            "partOfSpeech": pos,
                            "definitions": defs,
                            "examples": examples
                        }));
                    }
                }
            }
            if !entries.is_empty() {
                let mut res = json!({
                    "word": word,
                    "language": lang,
                    "entries": entries,
                    "source": "FreeDictionaryAPI"
                });
                if !phonetic.is_empty() {
                    res["phonetic"] = json!(phonetic);
                }
                return res;
            }
        }

        // 3. Datamuse fallback
        let dm_url = format!("https://api.datamuse.com/words?sp={enc_word}&md=d&max=1");
        if let Ok(resp) = self
            .client
            .get(&dm_url)
            .header("User-Agent", USER_AGENT)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            && resp.status().is_success()
            && let Ok(Value::Array(arr)) = resp.json::<Value>().await
            && let Some(item) = arr.first()
            && let Some(raw_defs) = item.get("defs").and_then(|v| v.as_array())
        {
            let mut entries = Vec::new();
            for rd in raw_defs.iter().filter_map(|v| v.as_str()).take(3) {
                let (pos, d_text) = if let Some((tag, text)) = rd.split_once('\t') {
                    let pos_name = match tag {
                        "n" => "Noun".to_string(),
                        "v" => "Verb".to_string(),
                        "adj" => "Adjective".to_string(),
                        "adv" => "Adverb".to_string(),
                        "u" => "General".to_string(),
                        other => other.to_uppercase(),
                    };
                    (pos_name, text)
                } else {
                    ("General".to_string(), rd)
                };
                entries.push(json!({
                    "partOfSpeech": pos,
                    "definitions": [d_text],
                    "examples": []
                }));
            }
            if !entries.is_empty() {
                return json!({
                    "word": word,
                    "language": lang,
                    "entries": entries,
                    "source": "Datamuse"
                });
            }
        }

        json!({
            "word": word,
            "language": lang,
            "entries": [],
            "error": "not_found"
        })
    }

    pub async fn translate_text(&self, text: &str, target_lang: &str, source_lang: &str) -> Value {
        let clean = text.trim();
        if clean.is_empty() {
            return json!({ "error": "empty_text", "translated_text": "", "original_text": "" });
        }

        let key_snippet: String = clean.chars().take(120).collect();
        let cache_key = format!(
            "{}:{}:{}",
            source_lang.to_lowercase(),
            target_lang.to_lowercase(),
            key_snippet
        );
        if let Some(cached) = self.db.get_lookup("translation", &cache_key) {
            return cached;
        }

        let result = self.fetch_translation(clean, target_lang, source_lang).await;
        if result.get("error").is_none() {
            self.db.set_lookup("translation", &cache_key, &result);
        }
        result
    }

    async fn fetch_translation(&self, text: &str, target_lang: &str, source_lang: &str) -> Value {
        let enc_text = utf8_percent_encode(text, NON_ALPHANUMERIC).to_string();

        // 1. Google Translate via dict-chrome-ex
        let g_url = format!(
            "https://clients5.google.com/translate_a/t?client=dict-chrome-ex&sl={source_lang}&tl={target_lang}&q={enc_text}"
        );
        if let Ok(resp) = self
            .client
            .get(&g_url)
            .header("User-Agent", USER_AGENT)
            .timeout(Duration::from_secs(6))
            .send()
            .await
            && resp.status().is_success()
            && let Ok(Value::Array(arr)) = resp.json::<Value>().await
            && let Some(Value::Array(first)) = arr.first()
            && let Some(trans) = first.first().and_then(|v| v.as_str())
        {
            let detected = first
                .get(1)
                .and_then(|v| v.as_str())
                .unwrap_or(source_lang);
            return json!({
                "original_text": text,
                "translated_text": trans,
                "source_lang": detected,
                "target_lang": target_lang,
                "source": "Google"
            });
        }

        // 2. MyMemory fallback
        let src = if source_lang == "auto" {
            "en"
        } else {
            source_lang
        };
        let mm_url =
            format!("https://api.mymemory.translated.net/get?q={enc_text}&langpair={src}|{target_lang}");
        if let Ok(resp) = self
            .client
            .get(&mm_url)
            .header("User-Agent", USER_AGENT)
            .timeout(Duration::from_secs(6))
            .send()
            .await
            && resp.status().is_success()
            && let Ok(val) = resp.json::<Value>().await
            && let Some(trans) = val
                .get("responseData")
                .and_then(|d| d.get("translatedText"))
                .and_then(|t| t.as_str())
            && !trans.is_empty()
        {
            return json!({
                "original_text": text,
                "translated_text": trans,
                "source_lang": src,
                "target_lang": target_lang,
                "source": "MyMemory"
            });
        }

        json!({
            "original_text": text,
            "translated_text": "",
            "source_lang": source_lang,
            "target_lang": target_lang,
            "error": "translation_failed"
        })
    }
}
