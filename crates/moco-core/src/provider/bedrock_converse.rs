//! Amazon Bedrock Converse API (`POST {base}/model/{modelId}/converse-stream`), authenticated with a Bedrock API key
//! (`Authorization: Bearer`; no SigV4 yet). One request shape serves every Bedrock model that supports Converse
//! (Nova, Llama, Mistral, DeepSeek, gpt-oss, Claude...). The response is the AWS event-stream binary format
//! (`eventstream.rs`), one JSON event per frame.
//!
//! Verified live on macOS 10.7 and 10.14 (#4) with Nova, Mistral, DeepSeek and gpt-oss models (tool use, images,
//! inference profiles and auth/invalid-request errors). Prompt caching (`cachePoint`) is off by default: Nova rejects
//! `cachePoint` inside `toolConfig.tools` and Llama rejects prompt caching; caching-enabled models such as Claude on
//! Bedrock remain untested live.
//!
//! Differences from the other adapters worth knowing:
//! - Converse has no "tool choice: none". With `tools_disabled` (or a tool-less request whose history has tool calls,
//!   such as compaction) `toolConfig` stays in the request (Bedrock only accepts `toolUse`/`toolResult` together with
//!   a `toolConfig`) and a note at the very end of the final user message asks the model not to call them.
//! - Reasoning is shown but not replayed: other models' reasoning is not meant to be sent back, and the signatures
//!   Claude needs are out of scope for this adapter.
//! - `cachePoint` blocks are sent only when `prompt_cache` is on, because not every model supports them.
use super::eventstream::{Decoder, Frame};
use super::*;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const PROVIDER: &str = "bedrock-converse";

/// Appended to the final user message when tools are forbidden for a step (see the module notes).
const NO_TOOLS_NOTE: &str = "Do not call any tools in this reply; answer in text.";
/// Converse rejects blank text blocks, including tool results.
const EMPTY_RESULT: &str = "(no output)";

pub struct BedrockConverse {
    /// Mark the prompt prefix with `cachePoint` blocks. Off by default: only some models support them.
    pub prompt_cache: bool,
    pub api_key: Option<String>,
    /// Without a path, e.g. `https://bedrock-runtime.us-east-1.amazonaws.com`.
    pub base_url: String,
    pub headers: BTreeMap<String, String>,
    agent: ureq::Agent,
}

impl BedrockConverse {
    pub fn new(api_key: Option<String>, base_url: String, headers: BTreeMap<String, String>) -> Self {
        if let Some(k) = &api_key {
            crate::log::add_secret(k);
        }
        BedrockConverse { prompt_cache: false, api_key, base_url: base_url.trim_end_matches('/').to_string(), headers, agent: new_agent() }
    }

    /// The runtime endpoint of a region.
    pub fn base_url_for_region(region: &str) -> String {
        format!("https://bedrock-runtime.{region}.amazonaws.com")
    }
}

/// Percent-encode a path segment (model ids contain `:`, ARNs also `/`).
fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn image_format(media_type: &str) -> &str {
    match media_type {
        "image/jpeg" | "image/jpg" => "jpeg",
        other => other.strip_prefix("image/").unwrap_or(other),
    }
}

fn document_format(media_type: &str) -> &'static str {
    match media_type {
        "text/plain" => "txt",
        "text/markdown" => "md",
        "text/html" => "html",
        "text/csv" => "csv",
        "application/msword" => "doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        _ => "pdf",
    }
}

/// Converse allows only letters, digits, single spaces, hyphens, parentheses and square brackets in a document name.
fn document_name(name: &str) -> String {
    let stem = name.rsplit('/').next().unwrap_or(name);
    let mut out = String::new();
    for c in stem.chars() {
        let c = if c.is_ascii_alphanumeric() || matches!(c, '-' | '(' | ')' | '[' | ']') { c } else { ' ' };
        if c != ' ' || !out.ends_with(' ') {
            out.push(c);
        }
    }
    let out = out.trim().to_string();
    if out.is_empty() {
        "document".into()
    } else {
        out
    }
}

fn cache_point() -> Value {
    json!({"cachePoint": {"type": "default"}})
}

/// Converse wants alternating roles, so adjacent messages of one role are joined (e.g. a tool-result message followed
/// by a user text).
fn convert_messages(req: &Request) -> Vec<Value> {
    let mut out: Vec<(Role, Vec<Value>)> = vec![];
    for m in &req.messages {
        let mut results: Vec<Value> = vec![];
        let mut rest: Vec<Value> = vec![];
        for b in &m.content {
            match b {
                Block::Text(t) if !t.trim().is_empty() => rest.push(json!({"text": t})),
                Block::Text(_) | Block::Native { .. } => {}
                Block::Image { media_type, data } => rest.push(json!({"image": {"format": image_format(media_type), "source": {"bytes": data}}})),
                Block::Document { media_type, data, name } => {
                    rest.push(json!({"document": {"format": document_format(media_type), "name": document_name(name), "source": {"bytes": data}}}))
                }
                Block::ToolUse { id, name, input } => rest.push(json!({"toolUse": {"toolUseId": id, "name": name, "input": input}})),
                Block::ToolResult { id, content, is_error } => {
                    let text = if content.trim().is_empty() { EMPTY_RESULT } else { content.as_str() };
                    results.push(json!({"toolResult": {"toolUseId": id, "content": [{"text": text}], "status": if *is_error { "error" } else { "success" }}}));
                }
            }
        }
        // Tool results lead the message that answers the model's calls.
        results.extend(rest);
        if results.is_empty() {
            continue;
        }
        match out.last_mut().filter(|(r, _)| *r == m.role) {
            Some((_, c)) => c.extend(results),
            None => out.push((m.role, results)),
        }
    }
    out.into_iter().map(|(r, c)| json!({"role": if r == Role::User { "user" } else { "assistant" }, "content": c})).collect()
}

/// Converse rejects `toolUse` or `toolResult` blocks in `messages` unless `toolConfig` is defined.
/// When a tool-less request (such as compaction) replays tool history, synthesize minimal specs for
/// the referenced tools so Bedrock accepts the history.
fn history_tool_specs(messages: &[ChatMessage]) -> Vec<Value> {
    let mut names = BTreeSet::new();
    let mut has_tool_block = false;
    for m in messages {
        for b in &m.content {
            match b {
                Block::ToolUse { name, .. } => {
                    has_tool_block = true;
                    names.insert(name.as_str());
                }
                Block::ToolResult { .. } => has_tool_block = true,
                _ => {}
            }
        }
    }
    if !has_tool_block {
        return vec![];
    }
    if names.is_empty() {
        names.insert("tool");
    }
    names
        .into_iter()
        .map(|name| json!({"toolSpec": {"name": name, "description": "tool", "inputSchema": {"json": {"type": "object"}}}}))
        .collect()
}

/// Request body. With `cache` on, up to four cache points are set, as for Anthropic: after the tools, after the system
/// prompt, and after the last block of the final message and of the message three back (the end of the previous
/// step's request). `Request::tail` goes after them.
pub fn build_body(req: &Request, cache: bool) -> Value {
    let mut messages = convert_messages(req);
    if cache {
        let n = messages.len();
        for idx in [n.checked_sub(1), n.checked_sub(3)].into_iter().flatten() {
            if let Some(c) = messages[idx]["content"].as_array_mut() {
                c.push(cache_point());
            }
        }
    }
    let mut tools: Vec<Value> = if !req.tools.is_empty() {
        req.tools.iter().map(|t| json!({"toolSpec": {"name": t.name, "description": t.description, "inputSchema": {"json": t.schema}}})).collect()
    } else {
        history_tool_specs(&req.messages)
    };
    let mut tail: Vec<String> = req.tail.iter().cloned().collect();
    if (req.tools_disabled || req.tools.is_empty()) && !tools.is_empty() {
        tail.push(NO_TOOLS_NOTE.to_string());
    }
    if !tail.is_empty() {
        let blocks: Vec<Value> = tail.iter().map(|t| json!({"text": t})).collect();
        match messages.last_mut().filter(|m| m["role"] == "user").and_then(|m| m["content"].as_array_mut()) {
            Some(c) => c.extend(blocks),
            None => messages.push(json!({"role": "user", "content": blocks})),
        }
    }
    let mut body = json!({"messages": messages, "inferenceConfig": {"maxTokens": req.max_tokens}});
    if !req.system.is_empty() {
        let mut system = vec![json!({"text": req.system})];
        if cache {
            system.push(cache_point());
        }
        body["system"] = json!(system);
    }
    if !tools.is_empty() {
        if cache {
            tools.push(cache_point());
        }
        body["toolConfig"] = json!({"tools": tools});
    }
    super::effort::shape_converse(&mut body, req);
    body
}

fn looks_like_overflow(lower: &str) -> bool {
    ["input is too long", "too many tokens", "context window", "context length", "maximum context", "exceeds the max", "too many input tokens"].iter().any(|p| lower.contains(p))
}

/// Map an error by its exception name (`ThrottlingException`, from the stream or the `x-amzn-errortype` convention)
/// and/or HTTP status.
fn classify(status: u16, exception: &str, msg: String, retry_after_ms: Option<u64>) -> ProviderError {
    let lower = msg.to_lowercase();
    let exception = exception.to_lowercase();
    let is = |name: &str| exception.contains(name);
    match status {
        _ if looks_like_overflow(&lower) && (status == 400 || status == 0 || is("validation")) => ProviderError::ContextOverflow(msg),
        _ if is("accessdenied") || is("unrecognizedclient") || is("expiredtoken") || is("invalidsignature") => ProviderError::Auth(msg),
        _ if is("throttling") || is("servicequota") => ProviderError::RateLimit { retry_after_ms, message: msg },
        _ if is("internalserver") || is("serviceunavailable") || is("modeltimeout") || is("modelstreamerror") => ProviderError::Internal { retry_after_ms, message: msg },
        401 | 403 => ProviderError::Auth(msg),
        429 => ProviderError::RateLimit { retry_after_ms, message: msg },
        408 | 500..=599 => ProviderError::Internal { retry_after_ms, message: msg },
        _ => ProviderError::InvalidRequest(msg),
    }
}

pub fn classify_http(status: u16, body: &str, retry_after: Option<u64>) -> ProviderError {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let msg = v["message"].as_str().or_else(|| v["Message"].as_str()).map(String::from).unwrap_or_else(|| format!("HTTP {status}: {}", body.chars().take(300).collect::<String>()));
    // Bedrock names the exception in `x-amzn-ErrorType`, which `open_bytes` does not pass on; some bodies carry it too.
    let kind = v["__type"].as_str().or_else(|| v["type"].as_str()).unwrap_or("");
    classify(status, kind, msg, retry_after.map(|s| s * 1000))
}

/// A stream frame that is an error, not an event.
fn frame_error(f: &Frame) -> Option<ProviderError> {
    let kind = f.header(":message-type")?;
    if kind == "event" {
        return None;
    }
    let v: Value = serde_json::from_slice(&f.payload).unwrap_or(Value::Null);
    let msg = v["message"].as_str().or_else(|| f.header(":error-message")).unwrap_or("Bedrock reported an error in the stream").to_string();
    let name = f.header(":exception-type").or_else(|| f.header(":error-code")).unwrap_or("");
    Some(match classify(0, name, msg.clone(), None) {
        // An error frame we cannot place is treated as transient, like a dropped stream, unless it is a plain validation problem.
        ProviderError::InvalidRequest(m) if !name.to_lowercase().contains("validation") && !name.to_lowercase().contains("resourcenotfound") => ProviderError::Internal { retry_after_ms: None, message: m },
        other => other,
    })
}

#[derive(Default)]
pub struct Parser {
    /// Tool calls being streamed, by content block index: id, name, input JSON so far.
    tools: HashMap<u64, (String, String, String)>,
    stop: Option<String>,
    usage: Usage,
    calls: bool,
    metadata: bool,
}

impl Parser {
    /// One event frame: its `:event-type` and JSON payload.
    pub fn feed(&mut self, event_type: &str, v: &Value) -> Result<Vec<Event>, ProviderError> {
        let idx = v["contentBlockIndex"].as_u64().unwrap_or(0);
        let mut out = vec![];
        match event_type {
            "contentBlockStart" => {
                if let Some(t) = v["start"]["toolUse"].as_object() {
                    let id = t.get("toolUseId").and_then(Value::as_str).unwrap_or("").to_string();
                    let name = t.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                    out.push(Event::ToolInputStart { id: id.clone(), name: name.clone() });
                    self.tools.insert(idx, (id, name, String::new()));
                }
            }
            "contentBlockDelta" => {
                let d = &v["delta"];
                if let Some(t) = d["text"].as_str().filter(|t| !t.is_empty()) {
                    out.push(Event::TextDelta(t.into()));
                } else if let Some(i) = d["toolUse"]["input"].as_str() {
                    if let Some((_, _, json)) = self.tools.get_mut(&idx) {
                        json.push_str(i);
                    }
                } else if let Some(t) = d["reasoningContent"]["text"].as_str().filter(|t| !t.is_empty()) {
                    out.push(Event::ReasoningDelta(t.into()));
                }
            }
            "contentBlockStop" => {
                if let Some((id, name, json)) = self.tools.remove(&idx) {
                    self.calls = true;
                    out.push(super::parse_tool_input(id, name, &json));
                }
            }
            "messageStop" => {
                if let Some(r) = v["stopReason"].as_str() {
                    self.stop = Some(r.to_string());
                }
            }
            "metadata" => {
                let u = &v["usage"];
                let get = |k: &str| u[k].as_u64().unwrap_or(0);
                // Converse reports cache reads and writes beside `inputTokens`, which counts the rest of the prompt
                // (to be confirmed against the console, issue #4).
                self.usage = Usage { input: get("inputTokens"), output: get("outputTokens"), cache_read: get("cacheReadInputTokens"), cache_write: get("cacheWriteInputTokens") };
                self.metadata = true;
            }
            _ => {} // messageStart and anything newer
        }
        Ok(out)
    }

    /// The final event, once the body has ended. `Ok(None)` means the stream was cut off before the model finished.
    pub fn finish_event(&mut self) -> Result<Option<Event>, ProviderError> {
        let Some(stop) = self.stop.take() else { return Ok(None) };
        let reason = match stop.as_str() {
            "end_turn" | "stop_sequence" => FinishReason::EndTurn,
            "tool_use" => FinishReason::ToolUse,
            "max_tokens" => FinishReason::MaxTokens,
            "model_context_window_exceeded" => return Err(ProviderError::ContextOverflow("the model's context window was exceeded".into())),
            "guardrail_intervened" | "content_filtered" => return Err(ProviderError::ContentFilter(format!("the response was blocked by the provider ({stop})"))),
            _ if self.calls => FinishReason::ToolUse,
            other => FinishReason::Other(other.to_string()),
        };
        Ok(Some(Event::Finish { reason, usage: self.usage }))
    }
}

impl Provider for BedrockConverse {
    fn stream(&self, req: &Request, cancel: &AtomicBool, on_event: &mut dyn FnMut(Event)) -> Result<(), ProviderError> {
        let url = format!("{}/model/{}/converse-stream", self.base_url, encode_segment(&req.model));
        let mut call = self.agent.post(&url).set("content-type", "application/json");
        let bearer = self.api_key.as_ref().map(|k| format!("Bearer {k}"));
        if let Some(b) = &bearer {
            call = call.set("authorization", b);
        }
        for (k, v) in self.headers.iter().chain(req.overlay.headers.iter().map(|(k, v)| (k, v))) {
            call = call.set(k, v);
        }
        let body = build_body(req, self.prompt_cache).to_string();
        let mut shown: Vec<(&str, &str)> = bearer.iter().map(|b| ("authorization", b.as_str())).collect();
        shown.extend(self.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).chain(req.overlay.headers.iter().map(|(k, v)| (k.as_str(), v.as_str()))));
        super::trace_http(PROVIDER, &url, &shown, &body);
        let mut lines = super::open_bytes(PROVIDER, call, body, cancel, classify_http)?;
        let (mut decoder, mut parser) = (Decoder::default(), Parser::default());
        while let Some(chunk) = lines.next_chunk(cancel)? {
            decoder.push(&chunk);
            while let Some(frame) = decoder.next_frame()? {
                if let Some(e) = frame_error(&frame) {
                    return Err(e);
                }
                let v: Value = serde_json::from_slice(&frame.payload).map_err(|e| ProviderError::Internal { retry_after_ms: None, message: format!("bad event JSON: {e}") })?;
                for ev in parser.feed(frame.header(":event-type").unwrap_or(""), &v)? {
                    on_event(ev);
                }
            }
        }
        decoder.finish()?;
        match parser.finish_event()? {
            Some(ev) => {
                on_event(ev);
                Ok(())
            }
            None => Err(ProviderError::Transport { kind: TransportKind::Other, message: "stream ended before the model finished".into() }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::eventstream::encode;
    use super::super::testserver::*;
    use super::*;

    fn event(kind: &str, payload: &str) -> Vec<u8> {
        encode(&[(":event-type", kind), (":content-type", "application/json"), (":message-type", "event")], payload.as_bytes())
    }

    fn exception(kind: &str, message: &str) -> Vec<u8> {
        encode(&[(":exception-type", kind), (":content-type", "application/json"), (":message-type", "exception")], format!(r#"{{"message":"{message}"}}"#).as_bytes())
    }

    const STREAM: &[(&str, &str)] = &[
        ("messageStart", r#"{"role":"assistant"}"#),
        ("contentBlockDelta", r#"{"contentBlockIndex":0,"delta":{"reasoningContent":{"text":"Hmm."}}}"#),
        ("contentBlockDelta", r#"{"contentBlockIndex":0,"delta":{"reasoningContent":{"signature":"SIG"}}}"#),
        ("contentBlockStop", r#"{"contentBlockIndex":0}"#),
        ("contentBlockDelta", r#"{"contentBlockIndex":1,"delta":{"text":"Let me "}}"#),
        ("contentBlockDelta", r#"{"contentBlockIndex":1,"delta":{"text":"look."}}"#),
        ("contentBlockStop", r#"{"contentBlockIndex":1}"#),
        ("contentBlockStart", r#"{"contentBlockIndex":2,"start":{"toolUse":{"toolUseId":"tooluse_1","name":"read"}}}"#),
        ("contentBlockDelta", r#"{"contentBlockIndex":2,"delta":{"toolUse":{"input":"{\"pa"}}}"#),
        ("contentBlockDelta", r#"{"contentBlockIndex":2,"delta":{"toolUse":{"input":"th\":\"a.rs\"}"}}}"#),
        ("contentBlockStop", r#"{"contentBlockIndex":2}"#),
        ("contentBlockStart", r#"{"contentBlockIndex":3,"start":{"toolUse":{"toolUseId":"tooluse_2","name":"glob"}}}"#),
        ("contentBlockStop", r#"{"contentBlockIndex":3}"#),
        ("messageStop", r#"{"stopReason":"tool_use"}"#),
        ("metadata", r#"{"usage":{"inputTokens":25,"outputTokens":42,"totalTokens":67,"cacheReadInputTokens":5,"cacheWriteInputTokens":2},"metrics":{"latencyMs":300}}"#),
    ];

    fn stream_bytes() -> Vec<u8> {
        STREAM.iter().flat_map(|(k, p)| event(k, p)).collect()
    }

    fn parse(frames: &[(&str, &str)]) -> Result<(Vec<Event>, Option<Event>), ProviderError> {
        let mut p = Parser::default();
        let mut all = vec![];
        for (k, payload) in frames {
            all.extend(p.feed(k, &serde_json::from_str(payload).unwrap())?);
        }
        let fin = p.finish_event()?;
        Ok((all, fin))
    }

    #[test]
    fn a_turn_with_reasoning_text_and_two_calls() {
        let (ev, fin) = parse(STREAM).unwrap();
        assert_eq!(
            ev,
            vec![
                Event::ReasoningDelta("Hmm.".into()),
                Event::TextDelta("Let me ".into()),
                Event::TextDelta("look.".into()),
                Event::ToolInputStart { id: "tooluse_1".into(), name: "read".into() },
                Event::ToolCall { id: "tooluse_1".into(), name: "read".into(), input: json!({"path": "a.rs"}) },
                Event::ToolInputStart { id: "tooluse_2".into(), name: "glob".into() },
                Event::ToolCall { id: "tooluse_2".into(), name: "glob".into(), input: json!({}) },
            ]
        );
        assert_eq!(fin, Some(Event::Finish { reason: FinishReason::ToolUse, usage: Usage { input: 25, output: 42, cache_read: 5, cache_write: 2 } }));
    }

    #[test]
    fn stop_reasons() {
        let end = |reason: &str| parse(&[("messageStop", &format!(r#"{{"stopReason":"{reason}"}}"#))]);
        assert!(matches!(end("end_turn").unwrap().1, Some(Event::Finish { reason: FinishReason::EndTurn, .. })));
        assert!(matches!(end("stop_sequence").unwrap().1, Some(Event::Finish { reason: FinishReason::EndTurn, .. })));
        assert!(matches!(end("max_tokens").unwrap().1, Some(Event::Finish { reason: FinishReason::MaxTokens, .. })));
        assert!(matches!(end("something_new").unwrap().1, Some(Event::Finish { reason: FinishReason::Other(_), .. })));
        assert!(matches!(end("guardrail_intervened"), Err(ProviderError::ContentFilter(_))));
        assert!(matches!(end("content_filtered"), Err(ProviderError::ContentFilter(_))));
        assert!(matches!(end("model_context_window_exceeded"), Err(ProviderError::ContextOverflow(_))));
        assert_eq!(parse(&[("contentBlockDelta", r#"{"contentBlockIndex":0,"delta":{"text":"cut"}}"#)]).unwrap().1, None, "no stop reason: not complete");
    }

    #[test]
    fn a_tool_call_with_broken_json_is_a_bad_call() {
        let (ev, _) = parse(&[
            ("contentBlockStart", r#"{"contentBlockIndex":0,"start":{"toolUse":{"toolUseId":"t","name":"write"}}}"#),
            ("contentBlockDelta", r#"{"contentBlockIndex":0,"delta":{"toolUse":{"input":"{\"a\":"}}}"#),
            ("contentBlockStop", r#"{"contentBlockIndex":0}"#),
            ("messageStop", r#"{"stopReason":"max_tokens"}"#),
        ])
        .unwrap();
        assert!(matches!(ev.last(), Some(Event::BadToolCall { .. })), "{ev:?}");
    }

    #[test]
    fn http_error_classification() {
        let body = |m: &str| format!(r#"{{"message":"{m}"}}"#);
        assert!(matches!(classify_http(403, &body("You don't have access to the model with the specified model ID."), None), ProviderError::Auth(_)));
        assert!(matches!(classify_http(401, &body("invalid api key"), None), ProviderError::Auth(_)));
        assert_eq!(classify_http(429, &body("Too many requests, please wait before trying again."), Some(3)), ProviderError::RateLimit { retry_after_ms: Some(3000), message: "Too many requests, please wait before trying again.".into() });
        assert!(matches!(classify_http(400, &body("Input is too long for requested model."), None), ProviderError::ContextOverflow(_)));
        assert!(matches!(classify_http(400, &body("The provided model identifier is invalid."), None), ProviderError::InvalidRequest(_)));
        assert!(matches!(classify_http(400, &body("This model doesn't support tool use."), None), ProviderError::InvalidRequest(_)));
        assert!(matches!(classify_http(404, &body("Could not resolve the foundation model"), None), ProviderError::InvalidRequest(_)));
        assert!(matches!(classify_http(503, &body("Bedrock is unable to process your request."), None), ProviderError::Internal { .. }));
        assert!(matches!(classify_http(500, "not json", None), ProviderError::Internal { .. }));
    }

    #[test]
    fn exception_frames_map_like_http_errors() {
        let err = |kind: &str, msg: &str| {
            let mut d = Decoder::default();
            d.push(&exception(kind, msg));
            frame_error(&d.next_frame().unwrap().unwrap())
        };
        assert!(matches!(err("throttlingException", "slow down"), Some(ProviderError::RateLimit { .. })));
        assert!(matches!(err("modelStreamErrorException", "x"), Some(ProviderError::Internal { .. })));
        assert!(matches!(err("internalServerException", "x"), Some(ProviderError::Internal { .. })));
        assert!(matches!(err("serviceUnavailableException", "x"), Some(ProviderError::Internal { .. })));
        assert!(matches!(err("modelTimeoutException", "x"), Some(ProviderError::Internal { .. })));
        assert!(matches!(err("accessDeniedException", "x"), Some(ProviderError::Auth(_))));
        assert!(matches!(err("validationException", "bad field"), Some(ProviderError::InvalidRequest(_))));
        assert!(matches!(err("validationException", "Input is too long for requested model"), Some(ProviderError::ContextOverflow(_))));
        assert!(matches!(err("somethingNewException", "x"), Some(ProviderError::Internal { .. })), "unknown: transient");
        let mut d = Decoder::default();
        d.push(&event("metadata", "{}"));
        assert!(frame_error(&d.next_frame().unwrap().unwrap()).is_none());
    }

    fn request() -> Request {
        Request {
            model: "amazon.nova-pro-v1:0".into(),
            system: "sys".into(),
            messages: vec![
                ChatMessage {
                    role: Role::User,
                    content: vec![
                        Block::Text("read a.rs".into()),
                        Block::Image { media_type: "image/jpeg".into(), data: "QQ==".into() },
                        Block::Document { media_type: "application/pdf".into(), data: "UERG".into(), name: "my.report  v2.pdf".into() },
                    ],
                },
                ChatMessage {
                    role: Role::Assistant,
                    content: vec![
                        Block::Text("Let me look.".into()),
                        Block::Native { provider: "anthropic".into(), data: json!({"type": "thinking"}) },
                        Block::ToolUse { id: "c1".into(), name: "read".into(), input: json!({"path": "a.rs"}) },
                        Block::ToolUse { id: "c2".into(), name: "glob".into(), input: json!({}) },
                    ],
                },
                ChatMessage {
                    role: Role::User,
                    content: vec![
                        Block::Text("thanks".into()),
                        Block::ToolResult { id: "c1".into(), content: "1: fn a() {}".into(), is_error: false },
                        Block::ToolResult { id: "c2".into(), content: "".into(), is_error: true },
                    ],
                },
            ],
            tools: vec![
                ToolDef { name: "read".into(), description: "d".into(), schema: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}) },
                ToolDef { name: "glob".into(), description: "no params".into(), schema: json!({"type":"object","properties":{}}) },
            ],
            max_tokens: 100,
            ..Default::default()
        }
    }

    #[test]
    fn request_body_shape() {
        let b = build_body(&request(), false);
        assert_eq!(b["system"], json!([{"text": "sys"}]));
        assert_eq!(b["inferenceConfig"], json!({"maxTokens": 100}));
        let m = b["messages"].as_array().unwrap();
        assert_eq!(m[0]["content"][0], json!({"text": "read a.rs"}));
        assert_eq!(m[0]["content"][1], json!({"image": {"format": "jpeg", "source": {"bytes": "QQ=="}}}));
        assert_eq!(m[0]["content"][2], json!({"document": {"format": "pdf", "name": "my report v2 pdf", "source": {"bytes": "UERG"}}}), "document names are restricted");
        assert_eq!(m[1]["role"], "assistant");
        assert_eq!(m[1]["content"].as_array().unwrap().len(), 3, "another provider's replay data is not sent");
        assert_eq!(m[1]["content"][1], json!({"toolUse": {"toolUseId": "c1", "name": "read", "input": {"path": "a.rs"}}}));
        // Results come first, errors are marked, and a blank result is not sent blank.
        assert_eq!(m[2]["content"][0], json!({"toolResult": {"toolUseId": "c1", "content": [{"text": "1: fn a() {}"}], "status": "success"}}));
        assert_eq!(m[2]["content"][1], json!({"toolResult": {"toolUseId": "c2", "content": [{"text": EMPTY_RESULT}], "status": "error"}}));
        assert_eq!(m[2]["content"][2], json!({"text": "thanks"}));
        let t = &b["toolConfig"]["tools"];
        assert_eq!(t[0]["toolSpec"]["inputSchema"]["json"]["required"], json!(["path"]));
        assert!(b["toolConfig"].get("toolChoice").is_none());
        assert!(!b.to_string().contains("cachePoint"));
    }

    #[test]
    fn cache_points_tail_and_disabled_tools() {
        let mut r = request();
        r.tail = Some("TAIL".into());
        let b = build_body(&r, true);
        let point = json!({"cachePoint": {"type": "default"}});
        assert_eq!(b["system"][1], point);
        let tools = b["toolConfig"]["tools"].as_array().unwrap();
        assert_eq!(tools.last().unwrap(), &point);
        let m = b["messages"].as_array().unwrap();
        // Points after the last block of the final message and the one three back; the tail comes after them.
        let last = m[2]["content"].as_array().unwrap();
        assert_eq!(last[last.len() - 2], point);
        assert_eq!(last[last.len() - 1], json!({"text": "TAIL"}));
        assert_eq!(m[0]["content"].as_array().unwrap().last().unwrap(), &point);
        assert_eq!(b.to_string().matches("cachePoint").count(), 4, "Converse allows four");
        // Tools forbidden: they stay (prefix and history), a note ends the final message, after the tail.
        r.tools_disabled = true;
        let b = build_body(&r, false);
        assert!(b["toolConfig"]["tools"].as_array().unwrap().len() == 2);
        let last = b["messages"][2]["content"].as_array().unwrap().clone();
        assert_eq!(last[last.len() - 2], json!({"text": "TAIL"}));
        assert_eq!(last[last.len() - 1], json!({"text": NO_TOOLS_NOTE}));
        // Stable: the same history builds the same bytes.
        assert_eq!(build_body(&request(), true).to_string(), build_body(&request(), true).to_string());
    }

    #[test]
    fn adjacent_messages_of_one_role_are_joined_and_empty_ones_dropped() {
        let user = |t: &str| ChatMessage { role: Role::User, content: vec![Block::Text(t.into())] };
        let r = Request {
            messages: vec![user("a"), ChatMessage { role: Role::Assistant, content: vec![Block::Text("  ".into())] }, user("b")],
            ..Default::default()
        };
        let b = build_body(&r, false);
        assert_eq!(b["messages"], json!([{"role": "user", "content": [{"text": "a"}, {"text": "b"}]}]));
        // A history that ends with the assistant gets the tail as a user message of its own.
        let r = Request { messages: vec![user("a"), ChatMessage { role: Role::Assistant, content: vec![Block::Text("x".into())] }], tail: Some("T".into()), ..Default::default() };
        assert_eq!(build_body(&r, false)["messages"][2], json!({"role": "user", "content": [{"text": "T"}]}));
        // Plain text history without tools omits toolConfig.
        assert!(build_body(&r, false).get("toolConfig").is_none());
    }

    #[test]
    fn tool_less_request_with_tool_history_synthesizes_tool_config() {
        let mut r = request();
        r.tools.clear();
        let b = build_body(&r, false);
        let tools = b["toolConfig"]["tools"].as_array().expect("toolConfig must be present when messages have toolUse/toolResult");
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["toolSpec"]["name"], "glob");
        assert_eq!(tools[1]["toolSpec"]["name"], "read");
        let last = b["messages"][2]["content"].as_array().unwrap();
        assert_eq!(last.last().unwrap(), &json!({"text": NO_TOOLS_NOTE}));
    }

    #[test]
    fn the_overlay_body_reaches_the_request() {
        let mut r = request();
        r.overlay.body = Some(json!({"additionalModelRequestFields": {"reasoning_effort": "low"}, "inferenceConfig": {"temperature": 0.2}}));
        let b = build_body(&r, false);
        assert_eq!(b["additionalModelRequestFields"]["reasoning_effort"], "low");
        assert_eq!(b["inferenceConfig"], json!({"maxTokens": 100, "temperature": 0.2}));
    }

    #[test]
    fn model_ids_are_encoded_in_the_url_path() {
        assert_eq!(encode_segment("amazon.nova-pro-v1:0"), "amazon.nova-pro-v1%3A0");
        assert_eq!(encode_segment("us.meta.llama3-3-70b-instruct-v1:0"), "us.meta.llama3-3-70b-instruct-v1%3A0");
        assert_eq!(encode_segment("arn:aws:bedrock:us-east-1:1:inference-profile/x"), "arn%3Aaws%3Abedrock%3Aus-east-1%3A1%3Ainference-profile%2Fx");
        assert_eq!(BedrockConverse::base_url_for_region("eu-west-1"), "https://bedrock-runtime.eu-west-1.amazonaws.com");
    }

    #[test]
    fn http_round_trip() {
        let server = serve_raw(vec![
            event_stream(stream_bytes()),
            RawCanned { status: 403, headers: vec![], body: br#"{"message":"You don't have access to the model"}"#.to_vec() },
            event_stream(event("contentBlockDelta", r#"{"contentBlockIndex":0,"delta":{"text":"hi"}}"#)),
            event_stream([event("contentBlockDelta", r#"{"contentBlockIndex":0,"delta":{"text":"hi"}}"#), exception("throttlingException", "Too many requests")].concat()),
            event_stream({
                let mut b = stream_bytes();
                b.truncate(b.len() - 7);
                b
            }),
        ]);
        let p = BedrockConverse::new(Some("ABSK-test-key".into()), server.url.clone(), BTreeMap::new());
        let mut events = vec![];
        assert_eq!(p.stream(&request(), &AtomicBool::new(false), &mut |e| events.push(e)), Ok(()));
        assert!(matches!(events.last(), Some(Event::Finish { reason: FinishReason::ToolUse, usage: Usage { input: 25, .. } })), "{events:?}");
        assert!(events.contains(&Event::TextDelta("look.".into())));
        let (head, req_body) = server.requests.lock().unwrap()[0].clone();
        assert!(head.starts_with("POST /model/amazon.nova-pro-v1%3A0/converse-stream"), "{head}");
        assert!(head.to_lowercase().contains("authorization: bearer absk-test-key"), "{head}");
        assert_eq!(serde_json::from_str::<Value>(&req_body).unwrap()["messages"][0]["role"], "user");
        // 403: access to the model not granted.
        assert!(matches!(p.stream(&request(), &AtomicBool::new(false), &mut |_| {}), Err(ProviderError::Auth(_))));
        // A body that ends after some text, without a stop reason, is a dropped connection.
        let r = p.stream(&request(), &AtomicBool::new(false), &mut |_| {});
        assert!(matches!(r, Err(ProviderError::Transport { .. })), "{r:?}");
        // An exception frame after some output fails the step with the mapped error.
        let mut seen = vec![];
        let r = p.stream(&request(), &AtomicBool::new(false), &mut |e| seen.push(e));
        assert!(matches!(r, Err(ProviderError::RateLimit { .. })), "{r:?}");
        assert_eq!(seen, vec![Event::TextDelta("hi".into())]);
        // A body cut in the middle of a frame.
        let r = p.stream(&request(), &AtomicBool::new(false), &mut |_| {});
        assert!(matches!(r, Err(ProviderError::Transport { .. })), "{r:?}");
    }

    #[test]
    fn no_key_sends_no_authorization_header() {
        let server = serve_raw(vec![event_stream(stream_bytes())]);
        let p = BedrockConverse::new(None, server.url.clone(), BTreeMap::new());
        p.stream(&request(), &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert!(!server.requests.lock().unwrap()[0].0.to_lowercase().contains("authorization"));
    }
}
