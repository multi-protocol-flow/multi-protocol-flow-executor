//! OpenAI-compatible provider client and SSE parser.
//!
//! Ported behaviour-equivalently from `openaiClient.ts`.

use crate::sanitize::{safe_json_arguments, sanitize_chat_messages};
use crate::wire::{
    AiFunctionCall, AiMessage, AiMessageRole, AiProviderConfig, AiTestConnectionResult,
    AiToolCall, AiToolDefinition, ChatCompletionResult,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Streaming callbacks sink.
pub trait StreamSink: Send {
    /// Content delta.
    fn on_content(&mut self, _text: &str) {}
    /// Thought delta.
    fn on_thought(&mut self, _text: &str) {}
    /// Tool call snapshot update.
    fn on_tool_calls(&mut self, _calls: &[AiToolCall]) {}
}

/// Normalize an OpenAI-compatible base URL.
///
/// Trims trailing slashes, strips a trailing `/chat/completions`, and appends
/// `/v1` when the URL has no path segment.
pub fn normalize_base_url(url: &str) -> String {
    let mut cleaned = url.trim().trim_end_matches('/').to_string();
    if cleaned.is_empty() {
        return cleaned;
    }
    if let Some(stripped) = cleaned.strip_suffix("/chat/completions") {
        cleaned = stripped.to_string();
    }
    if let Some(pos) = cleaned.find("://") {
        let rest = &cleaned[pos + 3..];
        match rest.find('/') {
            None => cleaned.push_str("/v1"),
            Some(0) => cleaned.push_str("/v1"),
            _ => {}
        }
    }
    cleaned
}

fn install_tls_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

fn build_client(timeout: Duration) -> reqwest::Client {
    install_tls_provider();
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn build_streaming_client() -> reqwest::Client {
    install_tls_provider();
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(180))
        .tcp_keepalive(Some(Duration::from_secs(15)))
        .tcp_nodelay(true)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Human-friendly reqwest error chain (ported from `tauri_commands.rs`).
fn format_reqwest_error(e: &reqwest::Error) -> String {
    use std::error::Error;
    let mut messages: Vec<String> = Vec::new();
    let mut current: Option<&dyn Error> = Some(e);
    while let Some(err) = current {
        let msg = err.to_string();
        if !messages
            .iter()
            .any(|m| m == &msg || msg.contains(m.as_str()))
        {
            messages.push(msg);
        }
        current = err.source();
    }
    let detail = messages.join(" -> ");
    let lower = detail.to_lowercase();
    let hint = if e.is_timeout() || lower.contains("timed out") || lower.contains("timeout") {
        "Request timed out"
    } else if lower.contains("connection reset")
        || lower.contains("connection closed")
        || lower.contains("broken pipe")
        || e.is_body()
    {
        "Data stream interrupted (connection broken or reset by remote server or proxy)"
    } else if e.is_connect()
        || lower.contains("dns")
        || lower.contains("connection refused")
        || lower.contains("proxy")
    {
        "Failed to connect to host (check network, DNS, or proxy settings)"
    } else if e.is_decode() {
        "Response decoding error"
    } else {
        "Network request failed"
    };
    format!("[{}] {}", hint, detail)
}

fn apply_headers(
    mut req: reqwest::RequestBuilder,
    config: &AiProviderConfig,
) -> reqwest::RequestBuilder {
    req = req.header("Content-Type", "application/json");
    if let Some(headers) = &config.custom_headers {
        for (k, v) in headers {
            req = req.header(k, v);
        }
    }
    if !config.api_key.trim().is_empty() {
        req = req.header(
            "Authorization",
            format!("Bearer {}", config.api_key.trim()),
        );
    }
    req
}

fn extract_error_details(body: &str) -> String {
    match serde_json::from_str::<Value>(body) {
        Ok(v) => v
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
            .or_else(|| v.get("message").and_then(|m| m.as_str()))
            .map(|s| s.to_string())
            .unwrap_or_else(|| v.to_string()),
        Err(_) => body.to_string(),
    }
}

fn role_str(role: AiMessageRole) -> &'static str {
    match role {
        AiMessageRole::System => "system",
        AiMessageRole::User => "user",
        AiMessageRole::Assistant => "assistant",
        AiMessageRole::Tool => "tool",
    }
}

fn format_messages(messages: &[AiMessage]) -> Vec<Value> {
    sanitize_chat_messages(messages.to_vec())
        .into_iter()
        .map(|msg| {
            let mut formatted = serde_json::Map::new();
            formatted.insert("role".to_string(), json!(role_str(msg.role)));

            if msg.role == AiMessageRole::User
                && msg.images.as_ref().map(|i| !i.is_empty()).unwrap_or(false)
            {
                let mut parts: Vec<Value> = Vec::new();
                if !msg.content.is_empty() {
                    parts.push(json!({"type": "text", "text": msg.content}));
                }
                for img in msg.images.clone().unwrap_or_default() {
                    parts.push(json!({"type": "image_url", "image_url": {"url": img}}));
                }
                formatted.insert("content".to_string(), Value::Array(parts));
            } else {
                formatted.insert("content".to_string(), json!(msg.content));
            }

            if msg.role == AiMessageRole::Assistant {
                if let Some(calls) = &msg.tool_calls {
                    if !calls.is_empty() {
                        let tool_calls: Vec<Value> = calls
                            .iter()
                            .map(|tc| {
                                json!({
                                    "id": tc.id,
                                    "type": if tc.r#type.is_empty() { "function" } else { tc.r#type.as_str() },
                                    "function": {
                                        "name": tc.function.name,
                                        "arguments": safe_json_arguments(Some(&tc.function.arguments)),
                                    }
                                })
                            })
                            .collect();
                        formatted.insert("tool_calls".to_string(), Value::Array(tool_calls));
                    }
                }
            }

            if msg.role == AiMessageRole::Tool {
                if let Some(tcid) = &msg.tool_call_id {
                    formatted.insert("tool_call_id".to_string(), json!(tcid));
                    if let Some(name) = &msg.name {
                        if !name.is_empty() {
                            formatted.insert("name".to_string(), json!(name));
                        }
                    }
                    let content = if msg.content.trim().is_empty() {
                        "{}".to_string()
                    } else {
                        msg.content.clone()
                    };
                    formatted.insert("content".to_string(), json!(content));
                }
            }

            Value::Object(formatted)
        })
        .collect()
}

fn starts_with_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.len() >= needle.len()
        && haystack[..needle.len()]
            .iter()
            .zip(needle.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn find_tag(text: &str, tags: &[&str]) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut best: Option<(usize, usize)> = None;
    for (i, b) in bytes.iter().enumerate() {
        if *b != b'<' {
            continue;
        }
        for tag in tags {
            let tb = tag.as_bytes();
            if starts_with_ignore_case(&bytes[i..], tb)
                && best.map(|(idx, _)| i < idx).unwrap_or(true) {
                    best = Some((i, tb.len()));
                }
        }
    }
    best
}

fn find_partial_open_tag_index(text: &str) -> Option<usize> {
    let last_lt = text.rfind('<')?;
    if text.len() - last_lt < 9 {
        let candidate = text[last_lt..].to_lowercase();
        if "<think>".starts_with(&candidate) || "<thought>".starts_with(&candidate) {
            return Some(last_lt);
        }
    }
    None
}

fn find_partial_close_tag_index(text: &str) -> Option<usize> {
    if let Some(last_lt) = text.rfind("</") {
        if text.len() - last_lt < 10 {
            let candidate = text[last_lt..].to_lowercase();
            if "</think>".starts_with(&candidate) || "</thought>".starts_with(&candidate) {
                return Some(last_lt);
            }
        }
    }
    if text.ends_with('<') {
        return Some(text.len() - 1);
    }
    None
}

/// Streaming SSE parser (ported verbatim from `SseStreamParser`).
pub struct SseStreamParser {
    buffer: String,
    accumulated_content: String,
    accumulated_thought: String,
    in_think_block: bool,
    pending_tag_buffer: String,
    tool_calls_map: BTreeMap<usize, (String, String, String)>,
    finish_reason: Option<String>,
}

impl Default for SseStreamParser {
    fn default() -> Self {
        Self::new()
    }
}

impl SseStreamParser {
    /// Create an empty parser.
    pub fn new() -> Self {
        Self {
            buffer: String::new(),
            accumulated_content: String::new(),
            accumulated_thought: String::new(),
            in_think_block: false,
            pending_tag_buffer: String::new(),
            tool_calls_map: BTreeMap::new(),
            finish_reason: None,
        }
    }

    /// Feed a raw text chunk from the HTTP stream.
    pub fn feed_chunk(&mut self, chunk_text: &str, sink: &mut dyn StreamSink) {
        self.buffer.push_str(chunk_text);
        while let Some(pos) = self.buffer.find('\n') {
            let line = self.buffer[..pos].trim().to_string();
            self.buffer.drain(..pos + 1);
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            let Some(rest) = line.strip_prefix("data: ") else {
                continue;
            };
            let data_str = rest.trim();
            if data_str == "[DONE]" {
                continue;
            }
            let Ok(parsed) = serde_json::from_str::<Value>(data_str) else {
                continue;
            };
            let Some(choice) = parsed.get("choices").and_then(|c| c.get(0)) else {
                continue;
            };
            if let Some(fr) = choice.get("finish_reason").and_then(|v| v.as_str()) {
                if !fr.is_empty() {
                    self.finish_reason = Some(fr.to_string());
                }
            }
            let Some(delta) = choice.get("delta") else {
                continue;
            };

            let thought_chunk = ["reasoning_content", "reasoning", "thought"]
                .iter()
                .find_map(|key| {
                    delta
                        .get(*key)
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                })
                .map(|s| s.to_string());
            if let Some(t) = thought_chunk {
                self.append_thought(&t, sink);
            }

            if let Some(content_chunk) = delta
                .get("content")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                self.handle_content_chunk(content_chunk, sink);
            }

            if let Some(tc_deltas) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                let now = now_ms();
                for tc_delta in tc_deltas {
                    let index = tc_delta.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    let entry = self.tool_calls_map.entry(index).or_insert_with(|| {
                        let id = tc_delta
                            .get("id")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("call_{}_{}", now, index));
                        (id, String::new(), String::new())
                    });
                    if let Some(id) = tc_delta
                        .get("id")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        entry.0 = id.to_string();
                    }
                    if let Some(func) = tc_delta.get("function") {
                        if let Some(name) = func
                            .get("name")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                        {
                            entry.1.push_str(name);
                        }
                        if let Some(args) = func
                            .get("arguments")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                        {
                            entry.2.push_str(args);
                        }
                    }
                }
                let current: Vec<AiToolCall> = self
                    .tool_calls_map
                    .values()
                    .map(|(id, name, arguments)| AiToolCall {
                        id: id.clone(),
                        r#type: "function".to_string(),
                        function: AiFunctionCall {
                            name: name.clone(),
                            arguments: arguments.clone(),
                        },
                        output: None,
                    })
                    .collect();
                sink.on_tool_calls(&current);
            }
        }
    }

    fn append_content(&mut self, text: &str, sink: &mut dyn StreamSink) {
        if text.is_empty() {
            return;
        }
        self.accumulated_content.push_str(text);
        sink.on_content(text);
    }

    fn append_thought(&mut self, text: &str, sink: &mut dyn StreamSink) {
        if text.is_empty() {
            return;
        }
        self.accumulated_thought.push_str(text);
        sink.on_thought(text);
    }

    fn handle_content_chunk(&mut self, chunk: &str, sink: &mut dyn StreamSink) {
        let mut text = format!("{}{}", self.pending_tag_buffer, chunk);
        self.pending_tag_buffer.clear();

        while !text.is_empty() {
            if !self.in_think_block {
                if let Some((idx, len)) = find_tag(&text, &["<think>", "<thought>"]) {
                    let before = text[..idx].to_string();
                    self.append_content(&before, sink);
                    text = text[idx + len..].to_string();
                    self.in_think_block = true;
                } else if let Some(pidx) = find_partial_open_tag_index(&text) {
                    let before = text[..pidx].to_string();
                    self.append_content(&before, sink);
                    self.pending_tag_buffer = text[pidx..].to_string();
                    text.clear();
                } else {
                    let t = text.clone();
                    self.append_content(&t, sink);
                    text.clear();
                }
            } else if let Some((idx, len)) =
                find_tag(&text, &["</think>", "</thought>"])
            {
                let before = text[..idx].to_string();
                self.append_thought(&before, sink);
                text = text[idx + len..].to_string();
                self.in_think_block = false;
            } else if let Some(pidx) = find_partial_close_tag_index(&text) {
                let before = text[..pidx].to_string();
                self.append_thought(&before, sink);
                self.pending_tag_buffer = text[pidx..].to_string();
                text.clear();
            } else {
                let t = text.clone();
                self.append_thought(&t, sink);
                text.clear();
            }
        }
    }

    /// Flush pending tag buffer and return the aggregated completion result.
    pub fn get_result(&mut self, sink: &mut dyn StreamSink) -> ChatCompletionResult {
        if !self.pending_tag_buffer.is_empty() {
            let pending = std::mem::take(&mut self.pending_tag_buffer);
            if self.in_think_block {
                self.append_thought(&pending, sink);
            } else {
                self.append_content(&pending, sink);
            }
        }

        let tool_calls: Vec<AiToolCall> = self
            .tool_calls_map
            .values()
            .map(|(id, name, arguments)| AiToolCall {
                id: id.clone(),
                r#type: "function".to_string(),
                function: AiFunctionCall {
                    name: name.clone(),
                    arguments: safe_json_arguments(Some(arguments)),
                },
                output: None,
            })
            .collect();

        ChatCompletionResult {
            content: std::mem::take(&mut self.accumulated_content),
            thought: if self.accumulated_thought.is_empty() {
                None
            } else {
                Some(std::mem::take(&mut self.accumulated_thought))
            },
            tool_calls: if tool_calls.is_empty() {
                None
            } else {
                Some(tool_calls)
            },
            finish_reason: self.finish_reason.clone(),
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Stream a chat completion from an OpenAI-compatible endpoint.
pub async fn stream_chat_completion(
    provider: &AiProviderConfig,
    messages: &[AiMessage],
    tools: Option<&[AiToolDefinition]>,
    sink: &mut dyn StreamSink,
    mut cancel: watch::Receiver<bool>,
) -> Result<ChatCompletionResult, String> {
    if *cancel.borrow() {
        return Err("aborted".to_string());
    }
    let base = normalize_base_url(&provider.base_url);
    let endpoint = format!("{}/chat/completions", base);

    let mut request_body = serde_json::Map::new();
    request_body.insert("model".to_string(), json!(provider.model));
    request_body.insert("messages".to_string(), Value::Array(format_messages(messages)));
    request_body.insert("stream".to_string(), json!(true));
    request_body.insert(
        "temperature".to_string(),
        json!(provider.temperature.unwrap_or(0.1)),
    );
    if let Some(max_tokens) = provider.max_tokens {
        if max_tokens > 0 {
            request_body.insert("max_tokens".to_string(), json!(max_tokens));
        }
    }
    if let Some(tool_defs) = tools {
        if !tool_defs.is_empty() {
            request_body.insert(
                "tools".to_string(),
                serde_json::to_value(tool_defs)
                    .map_err(|e| format!("Failed to serialize tools: {e}"))?,
            );
            request_body.insert("tool_choice".to_string(), json!("auto"));
        }
    }

    log::info!(
        "[AI] stream_chat_completion endpoint={} model={} has_key={}",
        endpoint,
        provider.model,
        !provider.api_key.trim().is_empty()
    );

    let client = build_streaming_client();
    let req = client
        .post(&endpoint)
        .json(&Value::Object(request_body));
    let req = apply_headers(req, provider);

    let send_fut = req.send();
    tokio::pin!(send_fut);
    let mut cancel_open = true;
    let response = loop {
        if *cancel.borrow() {
            return Err("aborted".to_string());
        }
        if cancel_open {
            tokio::select! {
                res = &mut send_fut => break res.map_err(|e| format_reqwest_error(&e))?,
                changed = cancel.changed() => {
                    if changed.is_err() {
                        cancel_open = false;
                    } else if *cancel.borrow() {
                        return Err("aborted".to_string());
                    }
                }
            }
        } else {
            break send_fut.await.map_err(|e| format_reqwest_error(&e))?;
        }
    };

    if !response.status().is_success() {
        let status = response.status();
        let reason = status.canonical_reason().unwrap_or("");
        let body = {
            let text_fut = response.text();
            tokio::pin!(text_fut);
            loop {
                if *cancel.borrow() {
                    return Err("aborted".to_string());
                }
                if cancel_open {
                    tokio::select! {
                        res = &mut text_fut => break res.unwrap_or_default(),
                        changed = cancel.changed() => {
                            if changed.is_err() {
                                cancel_open = false;
                            } else if *cancel.borrow() {
                                return Err("aborted".to_string());
                            }
                        }
                    }
                } else {
                    break text_fut.await.unwrap_or_default();
                }
            }
        };
        let details = extract_error_details(&body);
        return Err(format!(
            "API Request Failed ({} {}): {}",
            status.as_u16(),
            reason,
            details
        ));
    }

    let mut response = response;
    let mut parser = SseStreamParser::new();
    let mut utf8_pending: Vec<u8> = Vec::new();
    loop {
        if *cancel.borrow() {
            return Err("aborted".to_string());
        }
        let chunk_res = if cancel_open {
            tokio::select! {
                res = response.chunk() => res,
                changed = cancel.changed() => {
                    if changed.is_err() {
                        cancel_open = false;
                    } else if *cancel.borrow() {
                        return Err("aborted".to_string());
                    }
                    continue;
                }
            }
        } else {
            response.chunk().await
        };
        match chunk_res {
            Ok(Some(bytes)) => {
                let text = decode_utf8_stream(&mut utf8_pending, &bytes);
                if !text.is_empty() {
                    parser.feed_chunk(&text, sink);
                }
            }
            Ok(None) => break,
            Err(e) => return Err(format_reqwest_error(&e)),
        }
    }
    if !utf8_pending.is_empty() {
        let tail = String::from_utf8_lossy(&utf8_pending).into_owned();
        utf8_pending.clear();
        parser.feed_chunk(&tail, sink);
    }

    // Flush any remaining buffered line without trailing newline.
    if !parser.buffer.is_empty() {
        let tail = std::mem::take(&mut parser.buffer);
        parser.feed_chunk(&format!("{}\n", tail), sink);
    }

    Ok(parser.get_result(sink))
}

/// Decode a raw HTTP body chunk while preserving incomplete trailing UTF-8
/// sequences for the next chunk.
fn decode_utf8_stream(pending: &mut Vec<u8>, chunk: &[u8]) -> String {
    pending.extend_from_slice(chunk);
    match std::str::from_utf8(pending) {
        Ok(text) => {
            let out = text.to_string();
            pending.clear();
            out
        }
        Err(err) if err.error_len().is_none() => {
            let valid = err.valid_up_to();
            let out = String::from_utf8_lossy(&pending[..valid]).into_owned();
            pending.drain(..valid);
            out
        }
        Err(_) => {
            let out = String::from_utf8_lossy(pending).into_owned();
            pending.clear();
            out
        }
    }
}

/// Test provider connectivity with a tiny completion request.
pub async fn test_connection(provider: &AiProviderConfig) -> AiTestConnectionResult {
    let start = Instant::now();
    let base = normalize_base_url(&provider.base_url);
    let endpoint = format!("{}/chat/completions", base);
    log::info!(
        "[AI] test_connection endpoint={} model={} has_key={}",
        endpoint,
        provider.model,
        !provider.api_key.trim().is_empty()
    );
    let client = build_client(Duration::from_secs(15));
    let req = client.post(&endpoint).json(&json!({
        "model": provider.model,
        "messages": [{"role": "user", "content": "hi"}],
        "max_tokens": 5
    }));
    let req = apply_headers(req, provider);
    match req.send().await {
        Ok(resp) => {
            let latency_ms = start.elapsed().as_millis() as u64;
            if resp.status().is_success() {
                AiTestConnectionResult {
                    success: true,
                    latency_ms,
                    error: None,
                }
            } else {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                AiTestConnectionResult {
                    success: false,
                    latency_ms,
                    error: Some(format!("HTTP {}: {}", status, body)),
                }
            }
        }
        Err(e) => {
            let latency_ms = start.elapsed().as_millis() as u64;
            AiTestConnectionResult {
                success: false,
                latency_ms,
                error: Some(format_reqwest_error(&e)),
            }
        }
    }
}

/// Fetch the model list from `GET {base}/models`.
pub async fn fetch_models(provider: &AiProviderConfig) -> Result<Vec<String>, String> {
    let base = normalize_base_url(&provider.base_url);
    let endpoint = format!("{}/models", base);
    log::info!(
        "[AI] fetch_models endpoint={} has_key={}",
        endpoint,
        !provider.api_key.trim().is_empty()
    );
    let client = build_client(Duration::from_secs(10));
    let req = client.get(&endpoint);
    let req = apply_headers(req, provider);
    let resp = req
        .send()
        .await
        .map_err(|e| format_reqwest_error(&e))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("HTTP {}: {}", status, body));
    }
    let json: Value = resp.json().await.map_err(|e| e.to_string())?;
    let mut models: Vec<String> = Vec::new();
    if let Some(data) = json.get("data").and_then(|d| d.as_array()) {
        for item in data {
            if let Some(id) = item.get("id").and_then(|i| i.as_str()) {
                models.push(id.to_string());
            }
        }
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CollectSink {
        content: String,
        thought: String,
        calls: Vec<Vec<AiToolCall>>,
    }
    impl StreamSink for CollectSink {
        fn on_content(&mut self, text: &str) {
            self.content.push_str(text);
        }
        fn on_thought(&mut self, text: &str) {
            self.thought.push_str(text);
        }
        fn on_tool_calls(&mut self, calls: &[AiToolCall]) {
            self.calls.push(calls.to_vec());
        }
    }

    #[test]
    fn decode_utf8_stream_preserves_split_characters() {
        let text = "你好世界";
        let bytes = text.as_bytes();
        let mut pending = Vec::new();
        let mut out = String::new();
        for chunk in bytes.chunks(2) {
            out.push_str(&super::decode_utf8_stream(&mut pending, chunk));
        }
        assert_eq!(out, text);
        assert!(pending.is_empty());
    }

    #[test]
    fn normalize_base_url_behaviour() {
        assert_eq!(normalize_base_url("https://api.example.com"), "https://api.example.com/v1");
        assert_eq!(normalize_base_url("https://api.example.com/"), "https://api.example.com/v1");
        assert_eq!(
            normalize_base_url("https://api.example.com/v1/chat/completions"),
            "https://api.example.com/v1"
        );
        assert_eq!(normalize_base_url("http://localhost:11434/v1"), "http://localhost:11434/v1");
        assert_eq!(normalize_base_url("  "), "");
    }

    #[test]
    fn sse_parser_splits_think_blocks_and_tool_calls() {
        let mut parser = SseStreamParser::new();
        let mut sink = CollectSink {
            content: String::new(),
            thought: String::new(),
            calls: Vec::new(),
        };
        let chunks = [
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello <thi\"}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"nk>deep</th\"}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"ink> world\"},\"finish_reason\":\"stop\"}]}\n",
            "data: [DONE]\n",
        ];
        for c in chunks {
            parser.feed_chunk(c, &mut sink);
        }
        let res = parser.get_result(&mut sink);
        assert_eq!(res.content, "Hello  world");
        assert_eq!(res.thought.as_deref(), Some("deep"));
        assert_eq!(res.finish_reason.as_deref(), Some("stop"));
    }

    #[test]
    fn sse_parser_accumulates_tool_calls_by_index() {
        let mut parser = SseStreamParser::new();
        let mut sink = CollectSink {
            content: String::new(),
            thought: String::new(),
            calls: Vec::new(),
        };
        parser.feed_chunk(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"list_\",\"arguments\":\"{\\\"a\\\":\"}}]}}]}\n",
            &mut sink,
        );
        parser.feed_chunk(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"flows\",\"arguments\":\"1}\"}}]}}]}\n",
            &mut sink,
        );
        let res = parser.get_result(&mut sink);
        let calls = res.tool_calls.unwrap_or_default();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_1");
        assert_eq!(calls[0].function.name, "list_flows");
        assert_eq!(calls[0].function.arguments, "{\"a\":1}");
        assert!(!sink.calls.is_empty());
    }

    #[test]
    fn format_messages_handles_images_and_tool_results() {
        let msgs = vec![
            AiMessage {
                id: "u".into(),
                role: AiMessageRole::User,
                content: "look".into(),
                images: Some(vec!["data:image/png;base64,xx".into()]),
                ..AiMessage::default()
            },
            AiMessage {
                id: "a".into(),
                role: AiMessageRole::Assistant,
                tool_calls: Some(vec![AiToolCall {
                    id: "call_1".into(),
                    r#type: "function".into(),
                    function: AiFunctionCall {
                        name: "list_flows".into(),
                        arguments: "".into(),
                    },
                    output: None,
                }]),
                ..AiMessage::default()
            },
            AiMessage {
                id: "t".into(),
                role: AiMessageRole::Tool,
                tool_call_id: Some("call_1".into()),
                name: Some("list_flows".into()),
                content: "".into(),
                ..AiMessage::default()
            },
        ];
        let out = format_messages(&msgs);
        assert_eq!(out[0]["content"][0]["type"], "text");
        assert_eq!(out[0]["content"][1]["type"], "image_url");
        assert_eq!(out[1]["tool_calls"][0]["function"]["arguments"], "{}");
        assert_eq!(out[2]["content"], "{}");
        assert_eq!(out[2]["tool_call_id"], "call_1");
    }
}
