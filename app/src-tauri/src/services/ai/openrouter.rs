//! OpenRouter (OpenAI-compatible chat completions; one key, many vision models).

use super::Part;
use serde_json::{json, Value};

/// The provider's own words behind OpenRouter's generic "Provider returned error".
fn error_text(v: &Value) -> String {
    let mut msg = v["error"]["message"].as_str().unwrap_or("unknown error").to_string();
    let meta = &v["error"]["metadata"];
    if let Some(p) = meta["provider_name"].as_str() {
        msg.push_str(&format!(" [{p}]"));
    }
    let raw = match &meta["raw"] {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if !raw.trim().is_empty() {
        let short: String = raw.chars().take(300).collect();
        msg.push_str(&format!(": {short}"));
    }
    msg
}

pub fn ask(http: &reqwest::blocking::Client, key: &str, model: &str, parts: &[Part]) -> Result<String, String> {
    let content: Vec<Value> = parts
        .iter()
        .map(|p| match p {
            Part::Text(t) => json!({ "type": "text", "text": t }),
            Part::Jpeg(b64) => json!({ "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{b64}") } }),
        })
        .collect();
    // The answer is a short JSON array; a huge max_tokens is itself rejected by some providers.
    let body = json!({
        "model": model,
        "temperature": 0,
        "max_tokens": 2048,
        "messages": [{ "role": "user", "content": content }]
    });
    let resp = http
        .post(super::endpoint(&["openrouter", "ai"], "/api/v1/chat/completions"))
        .bearer_auth(key)
        .header("X-Title", "Emberstamp")
        .json(&body)
        .send()
        .map_err(|e| format!("could not reach OpenRouter: {e}"))?;
    let status = resp.status();
    let v: Value = resp.json().map_err(|e| format!("OpenRouter sent something unreadable ({status}): {e}"))?;
    if !status.is_success() {
        return Err(format!("OpenRouter said {status}: {}", error_text(&v)));
    }
    let content = &v["choices"][0]["message"]["content"];
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join(""),
        _ => String::new(),
    };
    if text.trim().is_empty() {
        return Err("OpenRouter gave no answer (try another model)".into());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_providers_reason() {
        let v = json!({"error": {"message": "Provider returned error", "metadata": {"provider_name": "X", "raw": "too many images"}}});
        let t = error_text(&v);
        assert!(t.contains("[X]") && t.contains("too many images"));
    }
}
