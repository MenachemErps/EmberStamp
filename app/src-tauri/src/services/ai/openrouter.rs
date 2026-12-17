//! OpenRouter (OpenAI-compatible chat completions; one key, many vision models).

use super::Part;
use serde_json::{json, Value};

/// Keep the provider's explanation, but never let it echo the configured key into the UI or log.
fn error_text(v: &Value, key: &str) -> String {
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
        msg.push_str(": ");
        msg.push_str(&raw);
    }
    let msg = if key.is_empty() { msg } else { msg.replace(key, "[redacted]") };
    msg.chars().take(500).collect()
}

fn answer(v: &Value, key: &str) -> Result<String, String> {
    // OpenRouter can return a provider error inside a successful HTTP response.
    if !v["error"].is_null() {
        return Err(format!("OpenRouter reported an error: {}", error_text(v, key)));
    }
    let choice = &v["choices"][0];
    if !choice["error"].is_null() {
        return Err(format!("OpenRouter's model failed: {}", error_text(choice, key)));
    }
    let message = &choice["message"];
    if message["refusal"].as_str().is_some_and(|s| !s.trim().is_empty()) {
        return Err("OpenRouter's model declined to answer".into());
    }
    match choice["finish_reason"].as_str() {
        Some("length") => return Err("OpenRouter cut off its answer. Try a smaller AI batch or a different vision model.".into()),
        Some("content_filter") => return Err("OpenRouter's model filtered its answer".into()),
        Some("error") => return Err("OpenRouter's model did not complete its answer".into()),
        _ => {}
    }
    let text = match &message["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join(""),
        _ => String::new(),
    };
    if text.trim().is_empty() {
        return Err("OpenRouter gave no answer (try another vision model)".into());
    }
    Ok(text)
}

pub fn ask(http: &reqwest::blocking::Client, key: &str, model: &str, parts: &[Part]) -> Result<String, String> {
    let content: Vec<Value> = parts
        .iter()
        .map(|p| match p {
            Part::Text(t) => json!({ "type": "text", "text": t }),
            Part::Jpeg(b64) => json!({ "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{b64}") } }),
        })
        .collect();
    let body = json!({
        "model": model,
        "temperature": 0,
        "max_tokens": 2048,
        "messages": [{ "role": "user", "content": content }]
    });
    let resp = http
        .post(super::endpoint(&["openrouter", "ai"], "/api/v1/chat/completions"))
        .bearer_auth(key)
        .header("X-Title", "RetroDate")
        .json(&body)
        .send()
        .map_err(|e| format!("could not reach OpenRouter: {}", e.without_url()))?;
    let status = resp.status();
    let v: Value = resp.json().map_err(|_| format!("OpenRouter sent an unreadable response ({status})"))?;
    if !status.is_success() {
        return Err(format!("OpenRouter said {status}: {}", error_text(&v, key)));
    }
    answer(&v, key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_providers_reason_without_echoing_the_key() {
        let v = json!({"error": {"message": "Provider returned error", "metadata": {"provider_name": "X", "raw": "too many images, key test-secret"}}});
        let t = error_text(&v, "test-secret");
        assert!(t.contains("[X]") && t.contains("too many images"));
        assert!(t.contains("[redacted]") && !t.contains("test-secret"));
    }

    #[test]
    fn does_not_use_partial_or_refused_answers() {
        let v = json!({"choices": [{"finish_reason": "length", "message": {"content": "[{\"photo\":1}"}}]});
        assert!(answer(&v, "").unwrap_err().contains("cut off"));
        let v = json!({"choices": [{"finish_reason": "stop", "message": {"content": "OK", "refusal": "declined"}}]});
        assert!(answer(&v, "").unwrap_err().contains("declined"));
        let v = json!({"choices": [{"finish_reason": "stop", "message": {"content": "OK"}}]});
        assert_eq!(answer(&v, "").unwrap(), "OK");
    }

    #[test]
    fn reads_errors_even_on_successful_http_responses() {
        let v = json!({"error": {"message": "upstream unavailable"}});
        assert!(answer(&v, "").unwrap_err().contains("upstream unavailable"));
        let v = json!({"choices": [{"error": {"message": "provider disconnected"}, "message": {"content": "partial"}}]});
        assert!(answer(&v, "").unwrap_err().contains("provider disconnected"));
    }
}
