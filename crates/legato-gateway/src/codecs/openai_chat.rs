use std::collections::HashMap;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::codecs::CodecError;
use crate::ir::{
    CanonicalContentPart, CanonicalMessage, CanonicalRequest, CanonicalResponse, CanonicalRole,
    CanonicalStopReason, CanonicalStreamEvent, CanonicalSystemBlock, CanonicalTool,
    CanonicalToolChoice, CanonicalUsage,
};
use crate::sse::{SseFrame, format_sse};

pub fn decode_request(body: &Value) -> Result<CanonicalRequest, CodecError> {
    let model = body["model"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CodecError::InvalidRequest("missing openai chat model".to_owned()))?
        .to_owned();

    let mut system = Vec::new();
    let mut messages = Vec::new();

    if let Some(raw_msgs) = body["messages"].as_array() {
        for m in raw_msgs {
            let role_str = m["role"].as_str().unwrap_or("user");
            if matches!(role_str, "system" | "developer") {
                let text = extract_text_content(&m["content"]);
                if !text.is_empty() {
                    system.push(CanonicalSystemBlock {
                        text,
                        cache_control: None,
                    });
                }
                continue;
            }
            if role_str == "tool" {
                let id = m["tool_call_id"].as_str().unwrap_or_default().to_owned();
                let content = extract_text_content(&m["content"]);
                messages.push(CanonicalMessage {
                    role: CanonicalRole::Tool,
                    parts: vec![CanonicalContentPart::ToolResult {
                        tool_call_id: id,
                        content,
                        is_error: false,
                    }],
                });
                continue;
            }

            let role = if role_str == "assistant" {
                CanonicalRole::Assistant
            } else {
                CanonicalRole::User
            };
            let mut parts = decode_openai_content(&m["content"]);
            if let Some(rc) = m["reasoning_content"]
                .as_str()
                .or_else(|| m["reasoning"].as_str())
                && !rc.is_empty()
            {
                parts.insert(
                    0,
                    CanonicalContentPart::Thinking {
                        text: rc.to_owned(),
                        signature: None,
                    },
                );
            }
            if let Some(tcs) = m["tool_calls"].as_array() {
                for tc in tcs {
                    let id = tc["id"]
                        .as_str()
                        .map(ToOwned::to_owned)
                        .unwrap_or_else(|| format!("call_{}", Uuid::new_v4().simple()));
                    let name = tc
                        .pointer("/function/name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let args = tc
                        .pointer("/function/arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}")
                        .to_owned();
                    parts.push(CanonicalContentPart::ToolCall {
                        id,
                        name,
                        arguments_json: args,
                    });
                }
            }
            messages.push(CanonicalMessage { role, parts });
        }
    }

    let mut tools = Vec::new();
    if let Some(raw_tools) = body["tools"].as_array() {
        for t in raw_tools {
            let func = if t["type"].as_str() == Some("function") && t["function"].is_object() {
                &t["function"]
            } else {
                t
            };
            if let Some(name) = func["name"].as_str() {
                tools.push(CanonicalTool {
                    name: name.to_owned(),
                    description: func["description"].as_str().map(ToOwned::to_owned),
                    input_schema: func
                        .get("parameters")
                        .cloned()
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                });
            }
        }
    }

    let tool_choice = body.get("tool_choice").and_then(|tc| match tc {
        Value::String(s) => match s.as_str() {
            "auto" => Some(CanonicalToolChoice::Auto),
            "required" => Some(CanonicalToolChoice::Any),
            "none" => Some(CanonicalToolChoice::None),
            _ => None,
        },
        Value::Object(_) => tc
            .pointer("/function/name")
            .and_then(Value::as_str)
            .map(|n| CanonicalToolChoice::Specific(n.to_owned())),
        _ => None,
    });

    let max_tokens = body["max_completion_tokens"]
        .as_u64()
        .or_else(|| body["max_tokens"].as_u64())
        .and_then(|v| u32::try_from(v).ok());

    let stop_sequences = match &body["stop"] {
        Value::String(s) => vec![s.clone()],
        Value::Array(arr) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect(),
        _ => Vec::new(),
    };

    Ok(CanonicalRequest {
        model,
        system,
        messages,
        tools,
        tool_choice,
        max_tokens,
        temperature: body["temperature"].as_f64(),
        top_p: body["top_p"].as_f64(),
        stop_sequences,
        stream: body["stream"].as_bool().unwrap_or(false),
        reasoning_effort: body["reasoning_effort"].as_str().map(ToOwned::to_owned),
    })
}

fn extract_text_content(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn decode_openai_content(val: &Value) -> Vec<CanonicalContentPart> {
    match val {
        Value::String(s) if !s.is_empty() => vec![CanonicalContentPart::Text(s.clone())],
        Value::Array(arr) => {
            let mut parts = Vec::new();
            for item in arr {
                match item["type"].as_str().unwrap_or_default() {
                    "text" => {
                        if let Some(t) = item["text"].as_str() {
                            parts.push(CanonicalContentPart::Text(t.to_owned()));
                        }
                    }
                    "image_url" => {
                        if let Some(url) = item.pointer("/image_url/url").and_then(Value::as_str) {
                            let detail = item
                                .pointer("/image_url/detail")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned);
                            parts.push(CanonicalContentPart::ImageUrl {
                                url: url.to_owned(),
                                detail,
                            });
                        }
                    }
                    _ => {}
                }
            }
            parts
        }
        _ => Vec::new(),
    }
}

#[must_use]
pub fn encode_request(req: &CanonicalRequest) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("model".to_owned(), json!(req.model));
    obj.insert("stream".to_owned(), json!(req.stream));
    if req.stream {
        obj.insert("stream_options".to_owned(), json!({"include_usage": true}));
    }

    let mut msgs = Vec::new();
    if !req.system.is_empty() {
        let joined = req
            .system
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        msgs.push(json!({"role": "system", "content": joined}));
    }

    for m in &req.messages {
        match m.role {
            CanonicalRole::Assistant => {
                let mut text_buf = String::new();
                let mut tool_calls = Vec::new();
                for p in &m.parts {
                    match p {
                        CanonicalContentPart::Text(t) => text_buf.push_str(t),
                        CanonicalContentPart::ToolCall {
                            id,
                            name,
                            arguments_json,
                        } => {
                            tool_calls.push(json!({
                                "id": id,
                                "type": "function",
                                "function": {"name": name, "arguments": arguments_json}
                            }));
                        }
                        CanonicalContentPart::Thinking { .. }
                        | CanonicalContentPart::RedactedThinking { .. }
                        | CanonicalContentPart::ImageUrl { .. }
                        | CanonicalContentPart::ImageBase64 { .. }
                        | CanonicalContentPart::ToolResult { .. } => {}
                    }
                }
                let mut msg = serde_json::Map::new();
                msg.insert("role".to_owned(), json!("assistant"));
                if text_buf.is_empty() && !tool_calls.is_empty() {
                    msg.insert("content".to_owned(), Value::Null);
                } else {
                    msg.insert("content".to_owned(), json!(text_buf));
                }
                if !tool_calls.is_empty() {
                    msg.insert("tool_calls".to_owned(), Value::Array(tool_calls));
                }
                msgs.push(Value::Object(msg));
            }
            CanonicalRole::User | CanonicalRole::Tool => {
                let mut user_parts: Vec<Value> = Vec::new();
                for p in &m.parts {
                    match p {
                        CanonicalContentPart::ToolResult {
                            tool_call_id,
                            content,
                            ..
                        } => {
                            if !user_parts.is_empty() {
                                msgs.push(build_user_msg(std::mem::take(&mut user_parts)));
                            }
                            msgs.push(json!({
                                "role": "tool",
                                "tool_call_id": tool_call_id,
                                "content": content
                            }));
                        }
                        CanonicalContentPart::Text(t) => {
                            user_parts.push(json!({"type": "text", "text": t}));
                        }
                        CanonicalContentPart::ImageUrl { url, detail } => {
                            let mut iu = serde_json::Map::new();
                            iu.insert("url".to_owned(), json!(url));
                            if let Some(d) = detail {
                                iu.insert("detail".to_owned(), json!(d));
                            }
                            user_parts.push(json!({"type": "image_url", "image_url": iu}));
                        }
                        CanonicalContentPart::ImageBase64 { media_type, data } => {
                            let data_uri = format!("data:{media_type};base64,{data}");
                            user_parts.push(json!({
                                "type": "image_url",
                                "image_url": {"url": data_uri}
                            }));
                        }
                        _ => {}
                    }
                }
                if !user_parts.is_empty() {
                    msgs.push(build_user_msg(user_parts));
                }
            }
        }
    }
    obj.insert("messages".to_owned(), Value::Array(msgs));

    if !req.tools.is_empty() {
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                let mut f = serde_json::Map::new();
                f.insert("name".to_owned(), json!(t.name));
                if let Some(d) = &t.description {
                    f.insert("description".to_owned(), json!(d));
                }
                f.insert("parameters".to_owned(), t.input_schema.clone());
                json!({"type": "function", "function": f})
            })
            .collect();
        obj.insert("tools".to_owned(), Value::Array(tools));
    }

    if let Some(tc) = &req.tool_choice {
        let v = match tc {
            CanonicalToolChoice::Auto => json!("auto"),
            CanonicalToolChoice::Any => json!("required"),
            CanonicalToolChoice::None => json!("none"),
            CanonicalToolChoice::Specific(name) => {
                json!({"type": "function", "function": {"name": name}})
            }
        };
        obj.insert("tool_choice".to_owned(), v);
    }

    if let Some(max) = req.max_tokens {
        obj.insert("max_tokens".to_owned(), json!(max));
    }
    if let Some(temp) = req.temperature {
        obj.insert("temperature".to_owned(), json!(temp));
    }
    if let Some(tp) = req.top_p {
        obj.insert("top_p".to_owned(), json!(tp));
    }
    if !req.stop_sequences.is_empty() {
        obj.insert("stop".to_owned(), json!(req.stop_sequences));
    }
    if let Some(effort) = &req.reasoning_effort {
        obj.insert("reasoning_effort".to_owned(), json!(effort));
    }

    Value::Object(obj)
}

fn build_user_msg(parts: Vec<Value>) -> Value {
    if parts.len() == 1 && parts[0]["type"].as_str() == Some("text") {
        return json!({"role": "user", "content": parts[0]["text"]});
    }
    json!({"role": "user", "content": parts})
}

pub fn decode_response(body: &Value) -> Result<CanonicalResponse, CodecError> {
    let id = body["id"]
        .as_str()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("chatcmpl_{}", Uuid::new_v4().simple()));
    let model = body["model"].as_str().unwrap_or_default().to_owned();
    let choice = body
        .pointer("/choices/0")
        .ok_or_else(|| CodecError::InvalidUpstream("openai chat missing choices[0]".to_owned()))?;
    let msg = &choice["message"];

    let mut parts = Vec::new();
    if let Some(rc) = msg["reasoning_content"]
        .as_str()
        .or_else(|| msg["reasoning"].as_str())
        && !rc.is_empty()
    {
        parts.push(CanonicalContentPart::Thinking {
            text: rc.to_owned(),
            signature: None,
        });
    }
    if let Some(text) = msg["content"].as_str()
        && !text.is_empty()
    {
        parts.push(CanonicalContentPart::Text(text.to_owned()));
    }
    if let Some(tcs) = msg["tool_calls"].as_array() {
        for tc in tcs {
            let tc_id = tc["id"]
                .as_str()
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("call_{}", Uuid::new_v4().simple()));
            let name = tc
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let args = tc
                .pointer("/function/arguments")
                .and_then(Value::as_str)
                .unwrap_or("{}")
                .to_owned();
            parts.push(CanonicalContentPart::ToolCall {
                id: tc_id,
                name,
                arguments_json: args,
            });
        }
    }

    let stop_reason = decode_finish_reason(choice["finish_reason"].as_str());
    let usage = decode_usage(&body["usage"]);
    Ok(CanonicalResponse {
        id,
        model,
        parts,
        stop_reason,
        usage,
    })
}

#[must_use]
pub fn encode_response(resp: &CanonicalResponse) -> Value {
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();
    for p in &resp.parts {
        match p {
            CanonicalContentPart::Text(t) => content.push_str(t),
            CanonicalContentPart::Thinking { text, .. } => reasoning.push_str(text),
            CanonicalContentPart::ToolCall {
                id,
                name,
                arguments_json,
            } => {
                tool_calls.push(json!({
                    "id": id,
                    "type": "function",
                    "function": {"name": name, "arguments": arguments_json}
                }));
            }
            _ => {}
        }
    }
    let mut message = serde_json::Map::new();
    message.insert("role".to_owned(), json!("assistant"));
    message.insert(
        "content".to_owned(),
        if content.is_empty() && !tool_calls.is_empty() {
            Value::Null
        } else {
            json!(content)
        },
    );
    if !reasoning.is_empty() {
        message.insert("reasoning_content".to_owned(), json!(reasoning));
    }
    if !tool_calls.is_empty() {
        message.insert("tool_calls".to_owned(), Value::Array(tool_calls));
    }

    json!({
        "id": resp.id,
        "object": "chat.completion",
        "created": chrono::Utc::now().timestamp(),
        "model": resp.model,
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": encode_finish_reason(resp.stop_reason)
        }],
        "usage": {
            "prompt_tokens": resp.usage.input_tokens,
            "completion_tokens": resp.usage.output_tokens,
            "total_tokens": resp.usage.input_tokens + resp.usage.output_tokens
        }
    })
}

fn decode_finish_reason(raw: Option<&str>) -> CanonicalStopReason {
    match raw {
        Some("tool_calls") | Some("function_call") => CanonicalStopReason::ToolUse,
        Some("length") => CanonicalStopReason::MaxTokens,
        Some("content_filter") => CanonicalStopReason::ContentFilter,
        _ => CanonicalStopReason::EndTurn,
    }
}

fn encode_finish_reason(reason: CanonicalStopReason) -> &'static str {
    match reason {
        CanonicalStopReason::ToolUse => "tool_calls",
        CanonicalStopReason::MaxTokens => "length",
        CanonicalStopReason::ContentFilter => "content_filter",
        CanonicalStopReason::EndTurn | CanonicalStopReason::StopSequence => "stop",
    }
}

fn decode_usage(val: &Value) -> CanonicalUsage {
    CanonicalUsage {
        input_tokens: val["prompt_tokens"].as_u64().unwrap_or(0),
        output_tokens: val["completion_tokens"].as_u64().unwrap_or(0),
        cache_read_tokens: val
            .pointer("/prompt_tokens_details/cached_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_write_tokens: 0,
        reasoning_tokens: val
            .pointer("/completion_tokens_details/reasoning_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    }
}

#[derive(Debug)]
pub struct OpenAiChatSseDecoder {
    model: String,
    started: bool,
    stopped: bool,
    tool_ids_by_index: HashMap<usize, String>,
}

impl OpenAiChatSseDecoder {
    #[must_use]
    pub fn new(model: String) -> Self {
        Self {
            model,
            started: false,
            stopped: false,
            tool_ids_by_index: HashMap::new(),
        }
    }

    pub fn push_frame(&mut self, frame: &SseFrame) -> Vec<CanonicalStreamEvent> {
        let data = frame.data.trim();
        if data == "[DONE]" {
            self.stopped = true;
            return vec![CanonicalStreamEvent::MessageStop];
        }
        let Ok(val) = serde_json::from_str::<Value>(data) else {
            return Vec::new();
        };
        let mut out = Vec::new();

        if !self.started {
            self.started = true;
            let id = val["id"]
                .as_str()
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("chatcmpl_{}", Uuid::new_v4().simple()));
            let model = val["model"].as_str().unwrap_or(&self.model).to_owned();
            out.push(CanonicalStreamEvent::MessageStart {
                id,
                model,
                input_tokens: val
                    .pointer("/usage/prompt_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            });
        }

        if let Some(choice) = val.pointer("/choices/0") {
            let delta = &choice["delta"];
            if let Some(rc) = delta["reasoning_content"]
                .as_str()
                .or_else(|| delta["reasoning"].as_str())
                && !rc.is_empty()
            {
                out.push(CanonicalStreamEvent::ThinkingDelta {
                    text: rc.to_owned(),
                });
            }
            if let Some(content) = delta["content"].as_str()
                && !content.is_empty()
            {
                out.push(CanonicalStreamEvent::TextDelta {
                    text: content.to_owned(),
                });
            }
            if let Some(tcs) = delta["tool_calls"].as_array() {
                for tc in tcs {
                    let idx = tc["index"].as_u64().unwrap_or(0) as usize;
                    let maybe_id = tc["id"].as_str().filter(|s| !s.is_empty());
                    let maybe_name = tc
                        .pointer("/function/name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty());
                    if let Some(name) = maybe_name {
                        let id = maybe_id
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| format!("call_{}", Uuid::new_v4().simple()));
                        self.tool_ids_by_index.insert(idx, id.clone());
                        out.push(CanonicalStreamEvent::ToolCallStart {
                            id,
                            name: name.to_owned(),
                        });
                    } else if let Some(id) = maybe_id {
                        self.tool_ids_by_index
                            .entry(idx)
                            .or_insert_with(|| id.to_owned());
                    }

                    if let Some(args) = tc.pointer("/function/arguments").and_then(Value::as_str)
                        && !args.is_empty()
                    {
                        let id = self
                            .tool_ids_by_index
                            .entry(idx)
                            .or_insert_with(|| format!("call_{}", Uuid::new_v4().simple()))
                            .clone();
                        out.push(CanonicalStreamEvent::ToolCallArgsDelta {
                            id,
                            arguments_delta: args.to_owned(),
                        });
                    }
                }
            }
            if let Some(reason_str) = choice["finish_reason"].as_str() {
                let usage = val.get("usage").filter(|u| u.is_object()).map(decode_usage);
                out.push(CanonicalStreamEvent::MessageDelta {
                    stop_reason: decode_finish_reason(Some(reason_str)),
                    usage,
                });
            }
        } else if let Some(u) = val.get("usage").filter(|u| u.is_object()) {
            out.push(CanonicalStreamEvent::UsageUpdate(decode_usage(u)));
        }

        out
    }

    pub fn finish(&mut self) -> Vec<CanonicalStreamEvent> {
        if self.stopped {
            return Vec::new();
        }
        self.stopped = true;
        vec![CanonicalStreamEvent::MessageStop]
    }
}

#[derive(Debug)]
pub struct OpenAiChatSseEncoder {
    id: String,
    model: String,
    created: i64,
    sent_role: bool,
    finished: bool,
    tool_index_by_id: HashMap<String, usize>,
    next_tool_index: usize,
    stop_reason: CanonicalStopReason,
    usage: CanonicalUsage,
}

impl OpenAiChatSseEncoder {
    #[must_use]
    pub fn new(model: String) -> Self {
        Self {
            id: format!("chatcmpl_{}", Uuid::new_v4().simple()),
            model,
            created: chrono::Utc::now().timestamp(),
            sent_role: false,
            finished: false,
            tool_index_by_id: HashMap::new(),
            next_tool_index: 0,
            stop_reason: CanonicalStopReason::EndTurn,
            usage: CanonicalUsage::default(),
        }
    }

    fn chunk(&mut self, delta: Value, finish_reason: Value) -> String {
        let mut d = delta;
        if !self.sent_role {
            self.sent_role = true;
            if let Some(map) = d.as_object_mut() {
                map.insert("role".to_owned(), json!("assistant"));
            }
        }
        let payload = json!({
            "id": self.id,
            "object": "chat.completion.chunk",
            "created": self.created,
            "model": self.model,
            "choices": [{
                "index": 0,
                "delta": d,
                "finish_reason": finish_reason
            }]
        });
        format_sse(None, &payload.to_string())
    }

    pub fn push_event(&mut self, ev: &CanonicalStreamEvent) -> Vec<String> {
        if self.finished {
            return Vec::new();
        }
        let mut out = Vec::new();
        match ev {
            CanonicalStreamEvent::MessageStart {
                id,
                model,
                input_tokens,
            } => {
                self.id = id.clone();
                if !model.is_empty() {
                    self.model = model.clone();
                }
                self.usage.input_tokens = *input_tokens;
            }
            CanonicalStreamEvent::TextDelta { text } => {
                if !text.is_empty() {
                    out.push(self.chunk(json!({"content": text}), Value::Null));
                }
            }
            CanonicalStreamEvent::ThinkingDelta { text } => {
                if !text.is_empty() {
                    out.push(self.chunk(json!({"reasoning_content": text}), Value::Null));
                }
            }
            CanonicalStreamEvent::ToolCallStart { id, name } => {
                let idx = *self.tool_index_by_id.entry(id.clone()).or_insert_with(|| {
                    let i = self.next_tool_index;
                    self.next_tool_index = self.next_tool_index.saturating_add(1);
                    i
                });
                self.stop_reason = CanonicalStopReason::ToolUse;
                out.push(self.chunk(
                    json!({
                        "tool_calls": [{
                            "index": idx,
                            "id": id,
                            "type": "function",
                            "function": {"name": name, "arguments": ""}
                        }]
                    }),
                    Value::Null,
                ));
            }
            CanonicalStreamEvent::ToolCallArgsDelta {
                id,
                arguments_delta,
            } => {
                let idx = *self.tool_index_by_id.entry(id.clone()).or_insert_with(|| {
                    let i = self.next_tool_index;
                    self.next_tool_index = self.next_tool_index.saturating_add(1);
                    i
                });
                out.push(self.chunk(
                    json!({
                        "tool_calls": [{
                            "index": idx,
                            "function": {"arguments": arguments_delta}
                        }]
                    }),
                    Value::Null,
                ));
            }
            CanonicalStreamEvent::UsageUpdate(u) => {
                self.usage = *u;
            }
            CanonicalStreamEvent::MessageDelta { stop_reason, usage } => {
                self.stop_reason = *stop_reason;
                if let Some(u) = usage {
                    if u.input_tokens > 0 {
                        self.usage.input_tokens = u.input_tokens;
                    }
                    if u.output_tokens > 0 {
                        self.usage.output_tokens = u.output_tokens;
                    }
                }
            }
            CanonicalStreamEvent::MessageStop => {
                out.extend(self.finish());
            }
            CanonicalStreamEvent::ThinkingSignatureDelta { .. }
            | CanonicalStreamEvent::RedactedThinking { .. } => {}
        }
        out
    }

    pub fn finish(&mut self) -> Vec<String> {
        if self.finished {
            return Vec::new();
        }
        self.finished = true;
        let mut out = Vec::new();
        let reason = if self.stop_reason == CanonicalStopReason::ToolUse
            && self.tool_index_by_id.is_empty()
        {
            CanonicalStopReason::EndTurn
        } else {
            self.stop_reason
        };
        out.push(self.chunk(json!({}), json!(encode_finish_reason(reason))));
        let usage_chunk = json!({
            "id": self.id,
            "object": "chat.completion.chunk",
            "created": self.created,
            "model": self.model,
            "choices": [],
            "usage": {
                "prompt_tokens": self.usage.input_tokens,
                "completion_tokens": self.usage.output_tokens,
                "total_tokens": self.usage.input_tokens + self.usage.output_tokens
            }
        });
        out.push(format_sse(None, &usage_chunk.to_string()));
        out.push(format_sse(None, "[DONE]"));
        out
    }
}
