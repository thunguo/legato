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
        .ok_or_else(|| CodecError::InvalidRequest("missing openai responses model".to_owned()))?
        .to_owned();

    let mut system = Vec::new();
    if let Some(instr) = body["instructions"].as_str()
        && !instr.is_empty()
    {
        system.push(CanonicalSystemBlock {
            text: instr.to_owned(),
            cache_control: None,
        });
    }

    let mut messages = Vec::new();
    match &body["input"] {
        Value::String(s) if !s.is_empty() => {
            messages.push(CanonicalMessage {
                role: CanonicalRole::User,
                parts: vec![CanonicalContentPart::Text(s.clone())],
            });
        }
        Value::Array(items) => {
            for item in items {
                let item_type = item["type"].as_str().unwrap_or("message");
                match item_type {
                    "function_call" => {
                        let id = item["call_id"]
                            .as_str()
                            .or_else(|| item["id"].as_str())
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| format!("call_{}", Uuid::new_v4().simple()));
                        let name = item["name"].as_str().unwrap_or_default().to_owned();
                        let args = item["arguments"].as_str().unwrap_or("{}").to_owned();
                        messages.push(CanonicalMessage {
                            role: CanonicalRole::Assistant,
                            parts: vec![CanonicalContentPart::ToolCall {
                                id,
                                name,
                                arguments_json: args,
                            }],
                        });
                    }
                    "function_call_output" => {
                        let call_id = item["call_id"].as_str().unwrap_or_default().to_owned();
                        let content = match &item["output"] {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        messages.push(CanonicalMessage {
                            role: CanonicalRole::Tool,
                            parts: vec![CanonicalContentPart::ToolResult {
                                tool_call_id: call_id,
                                content,
                                is_error: false,
                            }],
                        });
                    }
                    "reasoning" => {
                        let summary_text = item["summary"]
                            .as_array()
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|s| s["text"].as_str())
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .unwrap_or_default();
                        if !summary_text.is_empty() {
                            messages.push(CanonicalMessage {
                                role: CanonicalRole::Assistant,
                                parts: vec![CanonicalContentPart::Thinking {
                                    text: summary_text,
                                    signature: item["encrypted_content"]
                                        .as_str()
                                        .map(ToOwned::to_owned),
                                }],
                            });
                        }
                    }
                    _ => {
                        let role_str = item["role"].as_str().unwrap_or("user");
                        if matches!(role_str, "system" | "developer") {
                            let t = extract_responses_text(&item["content"]);
                            if !t.is_empty() {
                                system.push(CanonicalSystemBlock {
                                    text: t,
                                    cache_control: None,
                                });
                            }
                            continue;
                        }
                        let role = if role_str == "assistant" {
                            CanonicalRole::Assistant
                        } else {
                            CanonicalRole::User
                        };
                        let parts = decode_responses_parts(&item["content"]);
                        if !parts.is_empty() {
                            messages.push(CanonicalMessage { role, parts });
                        }
                    }
                }
            }
        }
        _ => {}
    }

    let mut tools = Vec::new();
    if let Some(raw_tools) = body["tools"].as_array() {
        for t in raw_tools {
            if t["type"].as_str() == Some("function")
                && let Some(name) = t["name"].as_str()
            {
                tools.push(CanonicalTool {
                    name: name.to_owned(),
                    description: t["description"].as_str().map(ToOwned::to_owned),
                    input_schema: t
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
        Value::Object(_) => tc["name"]
            .as_str()
            .map(|n| CanonicalToolChoice::Specific(n.to_owned())),
        _ => None,
    });

    Ok(CanonicalRequest {
        model,
        system,
        messages,
        tools,
        tool_choice,
        max_tokens: body["max_output_tokens"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok()),
        temperature: body["temperature"].as_f64(),
        top_p: body["top_p"].as_f64(),
        stop_sequences: Vec::new(),
        stream: body["stream"].as_bool().unwrap_or(false),
        reasoning_effort: body
            .pointer("/reasoning/effort")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    })
}

fn extract_responses_text(val: &Value) -> String {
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

fn decode_responses_parts(val: &Value) -> Vec<CanonicalContentPart> {
    match val {
        Value::String(s) if !s.is_empty() => vec![CanonicalContentPart::Text(s.clone())],
        Value::Array(arr) => {
            let mut out = Vec::new();
            for p in arr {
                match p["type"].as_str().unwrap_or_default() {
                    "input_text" | "output_text" | "text" => {
                        if let Some(t) = p["text"].as_str() {
                            out.push(CanonicalContentPart::Text(t.to_owned()));
                        }
                    }
                    "input_image" => {
                        if let Some(url) = p["image_url"].as_str() {
                            out.push(CanonicalContentPart::ImageUrl {
                                url: url.to_owned(),
                                detail: p["detail"].as_str().map(ToOwned::to_owned),
                            });
                        }
                    }
                    _ => {}
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

#[must_use]
pub fn encode_request(req: &CanonicalRequest) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("model".to_owned(), json!(req.model));
    obj.insert("stream".to_owned(), json!(req.stream));

    if !req.system.is_empty() {
        let joined = req
            .system
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        obj.insert("instructions".to_owned(), json!(joined));
    }

    let mut input = Vec::new();
    for m in &req.messages {
        match m.role {
            CanonicalRole::Assistant => {
                let mut text_parts = Vec::new();
                for p in &m.parts {
                    match p {
                        CanonicalContentPart::Text(t) if !t.is_empty() => {
                            text_parts.push(json!({"type": "output_text", "text": t}));
                        }
                        CanonicalContentPart::ToolCall {
                            id,
                            name,
                            arguments_json,
                        } => {
                            if !text_parts.is_empty() {
                                input.push(json!({
                                    "type": "message",
                                    "role": "assistant",
                                    "content": std::mem::take(&mut text_parts)
                                }));
                            }
                            input.push(json!({
                                "type": "function_call",
                                "call_id": id,
                                "name": name,
                                "arguments": arguments_json
                            }));
                        }
                        _ => {}
                    }
                }
                if !text_parts.is_empty() {
                    input.push(json!({
                        "type": "message",
                        "role": "assistant",
                        "content": text_parts
                    }));
                }
            }
            CanonicalRole::User | CanonicalRole::Tool => {
                let mut user_parts = Vec::new();
                for p in &m.parts {
                    match p {
                        CanonicalContentPart::ToolResult {
                            tool_call_id,
                            content,
                            ..
                        } => {
                            if !user_parts.is_empty() {
                                input.push(json!({
                                    "type": "message",
                                    "role": "user",
                                    "content": std::mem::take(&mut user_parts)
                                }));
                            }
                            input.push(json!({
                                "type": "function_call_output",
                                "call_id": tool_call_id,
                                "output": content
                            }));
                        }
                        CanonicalContentPart::Text(t) => {
                            user_parts.push(json!({"type": "input_text", "text": t}));
                        }
                        CanonicalContentPart::ImageUrl { url, detail } => {
                            let mut im = serde_json::Map::new();
                            im.insert("type".to_owned(), json!("input_image"));
                            im.insert("image_url".to_owned(), json!(url));
                            if let Some(d) = detail {
                                im.insert("detail".to_owned(), json!(d));
                            }
                            user_parts.push(Value::Object(im));
                        }
                        CanonicalContentPart::ImageBase64 { media_type, data } => {
                            user_parts.push(json!({
                                "type": "input_image",
                                "image_url": format!("data:{media_type};base64,{data}")
                            }));
                        }
                        _ => {}
                    }
                }
                if !user_parts.is_empty() {
                    input.push(json!({
                        "type": "message",
                        "role": "user",
                        "content": user_parts
                    }));
                }
            }
        }
    }
    obj.insert("input".to_owned(), Value::Array(input));

    if !req.tools.is_empty() {
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                let mut f = serde_json::Map::new();
                f.insert("type".to_owned(), json!("function"));
                f.insert("name".to_owned(), json!(t.name));
                if let Some(d) = &t.description {
                    f.insert("description".to_owned(), json!(d));
                }
                f.insert("parameters".to_owned(), t.input_schema.clone());
                Value::Object(f)
            })
            .collect();
        obj.insert("tools".to_owned(), Value::Array(tools));
    }

    if let Some(tc) = &req.tool_choice {
        let v = match tc {
            CanonicalToolChoice::Auto => json!("auto"),
            CanonicalToolChoice::Any => json!("required"),
            CanonicalToolChoice::None => json!("none"),
            CanonicalToolChoice::Specific(name) => json!({"type": "function", "name": name}),
        };
        obj.insert("tool_choice".to_owned(), v);
    }

    if let Some(max) = req.max_tokens {
        obj.insert("max_output_tokens".to_owned(), json!(max));
    }
    if let Some(temp) = req.temperature {
        obj.insert("temperature".to_owned(), json!(temp));
    }
    if let Some(tp) = req.top_p {
        obj.insert("top_p".to_owned(), json!(tp));
    }
    if let Some(effort) = &req.reasoning_effort {
        obj.insert(
            "reasoning".to_owned(),
            json!({"effort": effort, "summary": "auto"}),
        );
    }

    Value::Object(obj)
}

pub fn decode_response(body: &Value) -> Result<CanonicalResponse, CodecError> {
    let id = body["id"]
        .as_str()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("resp_{}", Uuid::new_v4().simple()));
    let model = body["model"].as_str().unwrap_or_default().to_owned();
    let mut parts = Vec::new();
    let mut saw_tool = false;

    if let Some(outputs) = body["output"].as_array() {
        for item in outputs {
            match item["type"].as_str().unwrap_or_default() {
                "message" => {
                    for p in decode_responses_parts(&item["content"]) {
                        parts.push(p);
                    }
                }
                "reasoning" => {
                    let summary = item["summary"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|s| s["text"].as_str())
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default();
                    if !summary.is_empty() {
                        parts.push(CanonicalContentPart::Thinking {
                            text: summary,
                            signature: item["encrypted_content"].as_str().map(ToOwned::to_owned),
                        });
                    }
                }
                "function_call" => {
                    saw_tool = true;
                    let call_id = item["call_id"]
                        .as_str()
                        .or_else(|| item["id"].as_str())
                        .map(ToOwned::to_owned)
                        .unwrap_or_else(|| format!("call_{}", Uuid::new_v4().simple()));
                    let name = item["name"].as_str().unwrap_or_default().to_owned();
                    let args = item["arguments"].as_str().unwrap_or("{}").to_owned();
                    parts.push(CanonicalContentPart::ToolCall {
                        id: call_id,
                        name,
                        arguments_json: args,
                    });
                }
                _ => {}
            }
        }
    }

    let stop_reason = if saw_tool {
        CanonicalStopReason::ToolUse
    } else if body["status"].as_str() == Some("incomplete") {
        CanonicalStopReason::MaxTokens
    } else {
        CanonicalStopReason::EndTurn
    };

    let usage = decode_responses_usage(&body["usage"]);
    Ok(CanonicalResponse {
        id,
        model,
        parts,
        stop_reason,
        usage,
    })
}

fn decode_responses_usage(u: &Value) -> CanonicalUsage {
    CanonicalUsage {
        input_tokens: u["input_tokens"].as_u64().unwrap_or(0),
        output_tokens: u["output_tokens"].as_u64().unwrap_or(0),
        cache_read_tokens: u
            .pointer("/input_tokens_details/cached_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_write_tokens: 0,
        reasoning_tokens: u
            .pointer("/output_tokens_details/reasoning_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    }
}

#[must_use]
pub fn encode_response(resp: &CanonicalResponse) -> Value {
    let mut output = Vec::new();
    let mut text_content = Vec::new();
    for p in &resp.parts {
        match p {
            CanonicalContentPart::Thinking { text, signature } => {
                let mut r = serde_json::Map::new();
                r.insert(
                    "id".to_owned(),
                    json!(format!("rs_{}", Uuid::new_v4().simple())),
                );
                r.insert("type".to_owned(), json!("reasoning"));
                r.insert("status".to_owned(), json!("completed"));
                r.insert(
                    "summary".to_owned(),
                    json!([{"type": "summary_text", "text": text}]),
                );
                if let Some(sig) = signature {
                    r.insert("encrypted_content".to_owned(), json!(sig));
                }
                output.push(Value::Object(r));
            }
            CanonicalContentPart::Text(t) => {
                text_content.push(json!({"type": "output_text", "text": t, "annotations": []}));
            }
            CanonicalContentPart::ToolCall {
                id,
                name,
                arguments_json,
            } => {
                if !text_content.is_empty() {
                    output.push(json!({
                        "id": format!("msg_{}", Uuid::new_v4().simple()),
                        "type": "message",
                        "role": "assistant",
                        "status": "completed",
                        "content": std::mem::take(&mut text_content)
                    }));
                }
                output.push(json!({
                    "id": format!("fc_{}", Uuid::new_v4().simple()),
                    "type": "function_call",
                    "status": "completed",
                    "call_id": id,
                    "name": name,
                    "arguments": arguments_json
                }));
            }
            _ => {}
        }
    }
    if !text_content.is_empty() || output.is_empty() {
        output.push(json!({
            "id": format!("msg_{}", Uuid::new_v4().simple()),
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": text_content
        }));
    }

    json!({
        "id": resp.id,
        "object": "response",
        "status": if resp.stop_reason == CanonicalStopReason::MaxTokens { "incomplete" } else { "completed" },
        "model": resp.model,
        "output": output,
        "usage": {
            "input_tokens": resp.usage.input_tokens,
            "output_tokens": resp.usage.output_tokens,
            "total_tokens": resp.usage.input_tokens + resp.usage.output_tokens
        }
    })
}

#[derive(Debug)]
pub struct OpenAiResponsesSseDecoder {
    model: String,
    call_ids_by_item: HashMap<String, String>,
    saw_tool: bool,
    stopped: bool,
}

impl OpenAiResponsesSseDecoder {
    #[must_use]
    pub fn new(model: String) -> Self {
        Self {
            model,
            call_ids_by_item: HashMap::new(),
            saw_tool: false,
            stopped: false,
        }
    }

    pub fn push_frame(&mut self, frame: &SseFrame) -> Vec<CanonicalStreamEvent> {
        let Ok(val) = serde_json::from_str::<Value>(&frame.data) else {
            return Vec::new();
        };
        let ev = frame
            .event
            .as_deref()
            .or_else(|| val["type"].as_str())
            .unwrap_or_default();
        let mut out = Vec::new();

        match ev {
            "response.created" => {
                let id = val
                    .pointer("/response/id")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("resp_{}", Uuid::new_v4().simple()));
                let model = val
                    .pointer("/response/model")
                    .and_then(Value::as_str)
                    .unwrap_or(&self.model)
                    .to_owned();
                out.push(CanonicalStreamEvent::MessageStart {
                    id,
                    model,
                    input_tokens: 0,
                });
            }
            "response.output_item.added" => {
                let item = &val["item"];
                if item["type"].as_str() == Some("function_call") {
                    self.saw_tool = true;
                    let item_id = item["id"].as_str().unwrap_or_default().to_owned();
                    let call_id = item["call_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .or_else(|| item["id"].as_str())
                        .map(ToOwned::to_owned)
                        .unwrap_or_else(|| format!("call_{}", Uuid::new_v4().simple()));
                    let name = item["name"].as_str().unwrap_or_default().to_owned();
                    if !item_id.is_empty() {
                        self.call_ids_by_item.insert(item_id, call_id.clone());
                    }
                    out.push(CanonicalStreamEvent::ToolCallStart { id: call_id, name });
                }
            }
            "response.output_text.delta" => {
                if let Some(delta) = val["delta"].as_str()
                    && !delta.is_empty()
                {
                    out.push(CanonicalStreamEvent::TextDelta {
                        text: delta.to_owned(),
                    });
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(delta) = val["delta"].as_str()
                    && !delta.is_empty()
                {
                    out.push(CanonicalStreamEvent::ThinkingDelta {
                        text: delta.to_owned(),
                    });
                }
            }
            "response.function_call_arguments.delta" => {
                if let Some(delta) = val["delta"].as_str()
                    && !delta.is_empty()
                {
                    let item_id = val["item_id"].as_str().unwrap_or_default();
                    let call_id =
                        self.call_ids_by_item
                            .get(item_id)
                            .cloned()
                            .unwrap_or_else(|| {
                                if item_id.is_empty() {
                                    "call_0".to_owned()
                                } else {
                                    item_id.to_owned()
                                }
                            });
                    out.push(CanonicalStreamEvent::ToolCallArgsDelta {
                        id: call_id,
                        arguments_delta: delta.to_owned(),
                    });
                }
            }
            "response.completed" | "response.incomplete" => {
                let usage = val
                    .pointer("/response/usage")
                    .filter(|u| u.is_object())
                    .map(decode_responses_usage);
                let stop_reason = if self.saw_tool {
                    CanonicalStopReason::ToolUse
                } else if ev == "response.incomplete" {
                    CanonicalStopReason::MaxTokens
                } else {
                    CanonicalStopReason::EndTurn
                };
                out.push(CanonicalStreamEvent::MessageDelta { stop_reason, usage });
                self.stopped = true;
                out.push(CanonicalStreamEvent::MessageStop);
            }
            _ => {}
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
struct ActiveToolItem {
    output_index: usize,
    item_id: String,
    call_id: String,
    name: String,
    arguments: String,
}

#[derive(Debug)]
struct ActiveTextItem {
    output_index: usize,
    item_id: String,
    text: String,
}

#[derive(Debug)]
struct ActiveReasoningItem {
    output_index: usize,
    item_id: String,
    summary: String,
}

/// Magpie-hardened OpenAI Responses SSE encoder:
/// safely tracks output_index & active item state across interleaved thinking,
/// redacted_thinking, text, and tool calls without any nil/stale references.
#[derive(Debug)]
pub struct OpenAiResponsesSseEncoder {
    response_id: String,
    model: String,
    started: bool,
    finished: bool,
    next_output_index: usize,
    active_text: Option<ActiveTextItem>,
    active_reasoning: Option<ActiveReasoningItem>,
    active_tool: Option<ActiveToolItem>,
    completed_outputs: Vec<Value>,
    stop_reason: CanonicalStopReason,
    usage: CanonicalUsage,
}

impl OpenAiResponsesSseEncoder {
    #[must_use]
    pub fn new(model: String) -> Self {
        Self {
            response_id: format!("resp_{}", Uuid::new_v4().simple()),
            model,
            started: false,
            finished: false,
            next_output_index: 0,
            active_text: None,
            active_reasoning: None,
            active_tool: None,
            completed_outputs: Vec::new(),
            stop_reason: CanonicalStopReason::EndTurn,
            usage: CanonicalUsage::default(),
        }
    }

    fn emit(event: &str, payload: Value) -> String {
        format_sse(Some(event), &payload.to_string())
    }

    fn ensure_started(&mut self, out: &mut Vec<String>) {
        if self.started {
            return;
        }
        self.started = true;
        let resp = json!({
            "id": self.response_id,
            "object": "response",
            "status": "in_progress",
            "model": self.model,
            "output": []
        });
        out.push(Self::emit(
            "response.created",
            json!({"type": "response.created", "response": resp}),
        ));
        out.push(Self::emit(
            "response.in_progress",
            json!({"type": "response.in_progress", "response": resp}),
        ));
    }

    fn close_all_active(&mut self, out: &mut Vec<String>) {
        if let Some(r) = self.active_reasoning.take() {
            let item = json!({
                "id": r.item_id,
                "type": "reasoning",
                "status": "completed",
                "summary": [{"type": "summary_text", "text": r.summary}]
            });
            out.push(Self::emit(
                "response.output_item.done",
                json!({
                    "type": "response.output_item.done",
                    "output_index": r.output_index,
                    "item": item
                }),
            ));
            self.completed_outputs.push(item);
        }
        if let Some(t) = self.active_text.take() {
            out.push(Self::emit(
                "response.output_text.done",
                json!({
                    "type": "response.output_text.done",
                    "item_id": t.item_id,
                    "output_index": t.output_index,
                    "content_index": 0,
                    "text": t.text
                }),
            ));
            let item = json!({
                "id": t.item_id,
                "type": "message",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": t.text, "annotations": []}]
            });
            out.push(Self::emit(
                "response.output_item.done",
                json!({
                    "type": "response.output_item.done",
                    "output_index": t.output_index,
                    "item": item
                }),
            ));
            self.completed_outputs.push(item);
        }
        if let Some(tc) = self.active_tool.take() {
            out.push(Self::emit(
                "response.function_call_arguments.done",
                json!({
                    "type": "response.function_call_arguments.done",
                    "item_id": tc.item_id,
                    "output_index": tc.output_index,
                    "arguments": tc.arguments
                }),
            ));
            let item = json!({
                "id": tc.item_id,
                "type": "function_call",
                "status": "completed",
                "call_id": tc.call_id,
                "name": tc.name,
                "arguments": tc.arguments
            });
            out.push(Self::emit(
                "response.output_item.done",
                json!({
                    "type": "response.output_item.done",
                    "output_index": tc.output_index,
                    "item": item
                }),
            ));
            self.completed_outputs.push(item);
        }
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
                if !id.is_empty() {
                    self.response_id = id.clone();
                }
                if !model.is_empty() {
                    self.model = model.clone();
                }
                self.usage.input_tokens = *input_tokens;
                self.ensure_started(&mut out);
            }
            CanonicalStreamEvent::ThinkingDelta { text } => {
                if text.is_empty() {
                    return out;
                }
                self.ensure_started(&mut out);
                if self.active_reasoning.is_none() {
                    self.close_all_active(&mut out);
                    let idx = self.next_output_index;
                    self.next_output_index = self.next_output_index.saturating_add(1);
                    let item_id = format!("rs_{}", Uuid::new_v4().simple());
                    out.push(Self::emit(
                        "response.output_item.added",
                        json!({
                            "type": "response.output_item.added",
                            "output_index": idx,
                            "item": {
                                "id": item_id,
                                "type": "reasoning",
                                "status": "in_progress",
                                "summary": []
                            }
                        }),
                    ));
                    self.active_reasoning = Some(ActiveReasoningItem {
                        output_index: idx,
                        item_id,
                        summary: String::new(),
                    });
                }
                if let Some(r) = self.active_reasoning.as_mut() {
                    r.summary.push_str(text);
                    out.push(Self::emit(
                        "response.reasoning_summary_text.delta",
                        json!({
                            "type": "response.reasoning_summary_text.delta",
                            "item_id": r.item_id,
                            "output_index": r.output_index,
                            "summary_index": 0,
                            "delta": text
                        }),
                    ));
                }
            }
            CanonicalStreamEvent::RedactedThinking { .. } => {
                // Close any prior active block cleanly (avoids Magpie issue #1786 nil-pointer bug).
                self.ensure_started(&mut out);
                self.close_all_active(&mut out);
            }
            CanonicalStreamEvent::TextDelta { text } => {
                if text.is_empty() {
                    return out;
                }
                self.ensure_started(&mut out);
                if self.active_text.is_none() {
                    self.close_all_active(&mut out);
                    let idx = self.next_output_index;
                    self.next_output_index = self.next_output_index.saturating_add(1);
                    let item_id = format!("msg_{}", Uuid::new_v4().simple());
                    out.push(Self::emit(
                        "response.output_item.added",
                        json!({
                            "type": "response.output_item.added",
                            "output_index": idx,
                            "item": {
                                "id": item_id,
                                "type": "message",
                                "role": "assistant",
                                "status": "in_progress",
                                "content": []
                            }
                        }),
                    ));
                    out.push(Self::emit(
                        "response.content_part.added",
                        json!({
                            "type": "response.content_part.added",
                            "item_id": item_id,
                            "output_index": idx,
                            "content_index": 0,
                            "part": {"type": "output_text", "text": "", "annotations": []}
                        }),
                    ));
                    self.active_text = Some(ActiveTextItem {
                        output_index: idx,
                        item_id,
                        text: String::new(),
                    });
                }
                if let Some(t) = self.active_text.as_mut() {
                    t.text.push_str(text);
                    out.push(Self::emit(
                        "response.output_text.delta",
                        json!({
                            "type": "response.output_text.delta",
                            "item_id": t.item_id,
                            "output_index": t.output_index,
                            "content_index": 0,
                            "delta": text
                        }),
                    ));
                }
            }
            CanonicalStreamEvent::ToolCallStart { id, name } => {
                self.ensure_started(&mut out);
                self.close_all_active(&mut out);
                let idx = self.next_output_index;
                self.next_output_index = self.next_output_index.saturating_add(1);
                let item_id = format!("fc_{}", Uuid::new_v4().simple());
                self.stop_reason = CanonicalStopReason::ToolUse;
                out.push(Self::emit(
                    "response.output_item.added",
                    json!({
                        "type": "response.output_item.added",
                        "output_index": idx,
                        "item": {
                            "id": item_id,
                            "type": "function_call",
                            "status": "in_progress",
                            "call_id": id,
                            "name": name,
                            "arguments": ""
                        }
                    }),
                ));
                self.active_tool = Some(ActiveToolItem {
                    output_index: idx,
                    item_id,
                    call_id: id.clone(),
                    name: name.clone(),
                    arguments: String::new(),
                });
            }
            CanonicalStreamEvent::ToolCallArgsDelta {
                id,
                arguments_delta,
            } => {
                if arguments_delta.is_empty() {
                    return out;
                }
                self.ensure_started(&mut out);
                let needs_open = self
                    .active_tool
                    .as_ref()
                    .is_none_or(|cur| cur.call_id != *id);
                if needs_open {
                    self.close_all_active(&mut out);
                    let idx = self.next_output_index;
                    self.next_output_index = self.next_output_index.saturating_add(1);
                    let item_id = format!("fc_{}", Uuid::new_v4().simple());
                    out.push(Self::emit(
                        "response.output_item.added",
                        json!({
                            "type": "response.output_item.added",
                            "output_index": idx,
                            "item": {
                                "id": item_id,
                                "type": "function_call",
                                "status": "in_progress",
                                "call_id": id,
                                "name": "tool",
                                "arguments": ""
                            }
                        }),
                    ));
                    self.active_tool = Some(ActiveToolItem {
                        output_index: idx,
                        item_id,
                        call_id: id.clone(),
                        name: "tool".to_owned(),
                        arguments: String::new(),
                    });
                }
                if let Some(tc) = self.active_tool.as_mut() {
                    tc.arguments.push_str(arguments_delta);
                    out.push(Self::emit(
                        "response.function_call_arguments.delta",
                        json!({
                            "type": "response.function_call_arguments.delta",
                            "item_id": tc.item_id,
                            "output_index": tc.output_index,
                            "delta": arguments_delta
                        }),
                    ));
                }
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
            CanonicalStreamEvent::ThinkingSignatureDelta { .. } => {}
        }
        out
    }

    pub fn finish(&mut self) -> Vec<String> {
        if self.finished {
            return Vec::new();
        }
        self.finished = true;
        let mut out = Vec::new();
        self.ensure_started(&mut out);
        self.close_all_active(&mut out);
        let status = if self.stop_reason == CanonicalStopReason::MaxTokens {
            "incomplete"
        } else {
            "completed"
        };
        let event_name = if status == "incomplete" {
            "response.incomplete"
        } else {
            "response.completed"
        };
        out.push(Self::emit(
            event_name,
            json!({
                "type": event_name,
                "response": {
                    "id": self.response_id,
                    "object": "response",
                    "status": status,
                    "model": self.model,
                    "output": self.completed_outputs,
                    "usage": {
                        "input_tokens": self.usage.input_tokens,
                        "output_tokens": self.usage.output_tokens,
                        "total_tokens": self.usage.input_tokens + self.usage.output_tokens
                    }
                }
            }),
        ));
        out
    }
}
