//! Google Gemini (generativelanguage.googleapis.com, v1beta `generateContent`).

use super::Part;
use serde_json::{json, Value};

pub fn ask(http: &reqwest::blocking::Client, key: &str, model: &str, parts: &[Part]) -> Result<String, String> {
    let url = super::endpoint(&["generativelanguage", "googleapis", "com"], &format!("/v1beta/models/{model}:generateContent"));
    let parts: Vec<Value> = parts
        .iter()
        .map(|p| match p {
            Part::Text(t) => json!({ "text": t }),
            Part::Jpeg(b64) => json!({ "inline_data": { "mime_type": "image/jpeg", "data": b64 } }),
        })
        .collect();
    let body = json!({
        "contents": [{ "role": "user", "parts": parts }],
        "generationConfig": { "temperature": 0, "maxOutputTokens": 8192 }
    });
    let resp = http
        .post(url)
        .header("x-goog-api-key", key)
        .json(&body)
        .send()
        .map_err(|e| format!("could not reach Gemini: {e}"))?;
    let status = resp.status();
    let v: Value = resp.json().map_err(|e| format!("Gemini sent something unreadable ({status}): {e}"))?;
    if !status.is_success() {
        let msg = v["error"]["message"].as_str().unwrap_or("unknown error");
        return Err(format!("Gemini said {status}: {msg}"));
    }
    let parts = v["candidates"][0]["content"]["parts"].as_array().cloned().unwrap_or_default();
    let text: String = parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("");
    if text.trim().is_empty() {
        let reason = v["candidates"][0]["finishReason"].as_str().unwrap_or("no text");
        return Err(format!("Gemini gave no answer ({reason})"));
    }
    Ok(text)
}
