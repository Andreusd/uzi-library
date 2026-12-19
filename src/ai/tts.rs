use crate::db::Database;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub fn ai_voices() -> Vec<Value> {
    vec![
        json!({
            "id": "Aoede",
            "name": "Aoede (Melodic & Expressive)",
            "gender": "female",
            "description": "Warm, melodious, and rich with emotion. Ideal for literature and storytelling."
        }),
        json!({
            "id": "Kore",
            "name": "Kore (Calm & Soothing)",
            "gender": "female",
            "description": "Gentle, clear, and steady. Perfect for non-fiction, essays, and relaxing reads."
        }),
        json!({
            "id": "Puck",
            "name": "Puck (Energetic & Dynamic)",
            "gender": "male",
            "description": "Lively, expressive, and engaging. Great for adventure and character dialogue."
        }),
        json!({
            "id": "Fenrir",
            "name": "Fenrir (Authoritative & Deep)",
            "gender": "male",
            "description": "Resonant, powerful, and commanding. Suited for epic fiction, history, and thrillers."
        }),
        json!({
            "id": "Charon",
            "name": "Charon (Steady & Contemplative)",
            "gender": "male",
            "description": "Deep, solemn, and thoughtful. Excellent for philosophy and dramatic narratives."
        }),
    ]
}

const VOICE_IDS: &[&str] = &["Aoede", "Kore", "Puck", "Fenrir", "Charon"];

/// Wraps raw 16-bit PCM bytes into a standard playable RIFF/WAVE container.
pub fn pcm_to_wav(
    pcm_bytes: &[u8],
    sample_rate: u32,
    num_channels: u16,
    sample_width: u16,
) -> Vec<u8> {
    let data_len = pcm_bytes.len() as u32;
    let byte_rate = sample_rate * (num_channels as u32) * (sample_width as u32);
    let block_align = num_channels * sample_width;
    let bits_per_sample = sample_width * 8;
    let chunk_size = 36 + data_len;

    let mut buf = Vec::with_capacity(44 + pcm_bytes.len());
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&chunk_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // AudioFormat = 1 (PCM)
    buf.extend_from_slice(&num_channels.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&bits_per_sample.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    buf.extend_from_slice(pcm_bytes);
    buf
}

fn cache_path_for(cache_dir: &Path, voice: &str, text: &str) -> PathBuf {
    let _ = fs::create_dir_all(cache_dir);
    let mut hasher = Sha256::new();
    hasher.update(format!("{}:{}", voice.trim(), text.trim()).as_bytes());
    let digest = hex::encode(hasher.finalize());
    cache_dir.join(format!("{digest}.wav"))
}

pub enum TtsError {
    BadRequest(String),
    Internal(String),
}

pub async fn synthesize_speech(
    db: &Database,
    client: &reqwest::Client,
    cache_dir: &Path,
    text: &str,
    voice: &str,
    api_key_override: Option<&str>,
) -> Result<Vec<u8>, TtsError> {
    let clean_text = text.trim();
    if clean_text.is_empty() {
        return Err(TtsError::BadRequest("Text cannot be empty".to_string()));
    }

    let voice_name = VOICE_IDS
        .iter()
        .copied()
        .find(|v| v.eq_ignore_ascii_case(voice.trim()))
        .unwrap_or("Aoede");

    // 1. Check disk cache
    let cpath = cache_path_for(cache_dir, voice_name, clean_text);
    if let Ok(md) = fs::metadata(&cpath)
        && md.len() > 44
        && let Ok(bytes) = fs::read(&cpath)
    {
        return Ok(bytes);
    }

    // 2. Resolve API key
    let key = api_key_override
        .map(String::from)
        .or_else(|| db.get_setting_str("gemini_api_key"))
        .or_else(|| std::env::var("GEMINI_API_KEY").ok())
        .unwrap_or_default()
        .trim()
        .to_string();
    if key.is_empty() {
        return Err(TtsError::BadRequest(
            "Gemini API key is not configured. Please enter your API key in AI Settings."
                .to_string(),
        ));
    }

    let payload = json!({
        "contents": [{ "parts": [{ "text": clean_text }] }],
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": {
                "voiceConfig": {
                    "prebuiltVoiceConfig": { "voiceName": voice_name }
                }
            }
        }
    });

    let models = [
        "gemini-3.8-flash-tts",
        "gemini-3.8-flash-lite-tts",
        "gemini-2.5-flash-preview-tts",
        "gemini-3.1-flash-tts-preview",
    ];

    let mut last_error = String::new();
    for model in models {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={key}"
        );
        for retry in 0..2 {
            match client
                .post(&url)
                .json(&payload)
                .timeout(Duration::from_secs(45))
                .send()
                .await
            {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if status == 200 {
                        let data: Value = resp
                            .json()
                            .await
                            .map_err(|e| TtsError::Internal(e.to_string()))?;
                        let parts = data
                            .get("candidates")
                            .and_then(|c| c.as_array())
                            .and_then(|a| a.first())
                            .and_then(|c| c.get("content"))
                            .and_then(|c| c.get("parts"))
                            .and_then(|p| p.as_array());

                        if let Some(parts) = parts {
                            for p in parts {
                                if let Some(inline) = p.get("inlineData") {
                                    let mime = inline
                                        .get("mimeType")
                                        .and_then(|m| m.as_str())
                                        .unwrap_or("")
                                        .to_lowercase();
                                    let b64 = inline
                                        .get("data")
                                        .and_then(|d| d.as_str())
                                        .unwrap_or("");
                                    let raw = BASE64
                                        .decode(b64)
                                        .map_err(|e| TtsError::Internal(e.to_string()))?;
                                    let wav_bytes = if mime.contains("wav") || raw.starts_with(b"RIFF")
                                    {
                                        raw
                                    } else {
                                        pcm_to_wav(&raw, 24000, 1, 2)
                                    };
                                    let _ = fs::write(&cpath, &wav_bytes);
                                    return Ok(wav_bytes);
                                }
                            }
                        }
                        last_error = "No audio inlineData found in Gemini response".to_string();
                        break;
                    } else if (status == 429 || status == 503) && retry == 0 {
                        tokio::time::sleep(Duration::from_millis(1200)).await;
                        continue;
                    } else {
                        let body = resp.text().await.unwrap_or_default();
                        let snippet: String = body.chars().take(300).collect();
                        last_error = format!("Gemini API returned status {status}: {snippet}");
                        break;
                    }
                }
                Err(e) => {
                    last_error = e.to_string();
                    break;
                }
            }
        }
    }

    Err(TtsError::Internal(format!(
        "Failed to synthesize speech: {last_error}"
    )))
}
