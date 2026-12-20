mod sse;

pub use self::sse::{AnthropicSseDecoder, AnthropicSseEncoder};

use serde_json::{Value, json};
use uuid::Uuid;

use crate::codecs::CodecError;
use crate::ir::{
    CanonicalContentPart, CanonicalMessage, CanonicalRequest, CanonicalResponse, CanonicalRole,
    CanonicalStopReason, CanonicalSystemBlock, CanonicalTool, CanonicalToolChoice, CanonicalUsage,
    effort_to_thinking_budget, thinking_budget_to_effort,
};

pub fn decode_request(body: &Value) -> Result<CanonicalRequest, CodecError> {
    let model = body["model"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CodecError::InvalidRequest("missing anthropic model".to_owned()))?
        .to_owned();

    let mut system = Vec::new();
    match &body["system"] {
        Value::String(s) if !s.is_empty() => {
            system.push(CanonicalSystemBlock {
                text: s.clone(),
                cache_control: None,
            });
        }
        Value::Array(items) => {
            for item in items {
                if let Some(text) = item["text"].as_str() {
                    system.push(CanonicalSystemBlock {
                        text: text.to_owned(),
                        cache_control: item.get("cache_control").cloned(),
                    });
                }
            }
        }
        _ => {}
    }

    let mut messages = Vec::new();
    if let Some(raw_msgs) = body["messages"].as_array() {
        for m in raw_msgs {
            let role = match m["role"].as_str() {
                Some("assistant") => CanonicalRole::Assistant,
                _ => CanonicalRole::User,
            };
            let parts = decode_content_blocks(&m["content"]);
            messages.push(CanonicalMessage { role, parts });
        }
    }

    let mut tools = Vec::new();
    if let Some(raw_tools) = body["tools"].as_array() {
        for t in raw_tools {
            if let Some(name) = t["name"].as_str() {
                tools.push(CanonicalTool {
                    name: name.to_owned(),
                    description: t["description"].as_str().map(ToOwned::to_owned),
                    input_schema: t
                        .get("input_schema")
                        .cloned()
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                });
            }
        }
    }

    let tool_choice = body
        .get("tool_choice")
        .and_then(|tc| match tc["type"].as_str()? {
            "auto" => Some(CanonicalToolChoice::Auto),
            "any" => Some(CanonicalToolChoice::Any),
            "none" => Some(CanonicalToolChoice::None),
            "tool" => tc["name"]
                .as_str()
                .map(|n| CanonicalToolChoice::Specific(n.to_owned())),
            _ => None,
        });

    let reasoning_effort = body
        .pointer("/thinking/budget_tokens")
        .and_then(Value::as_u64)
        .and_then(|b| u32::try_from(b).ok())
        .map(thinking_budget_to_effort)
        .or_else(|| {
            (body.pointer("/thinking/type").and_then(Value::as_str) == Some("adaptive"))
                .then(|| "high".to_owned())
        });

    let stop_sequences = body["stop_sequences"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();

    Ok(CanonicalRequest {
        model,
        system,
        messages,
        tools,
        tool_choice,
        max_tokens: body["max_tokens"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok()),
        temperature: body["temperature"].as_f64(),
        top_p: body["top_p"].as_f64(),
        stop_sequences,
        stream: body["stream"].as_bool().unwrap_or(false),
        reasoning_effort,
    })
}

fn decode_content_blocks(val: &Value) -> Vec<CanonicalContentPart> {
    match val {
        Value::String(s) => vec![CanonicalContentPart::Text(s.clone())],
        Value::Array(arr) => {
            let mut parts = Vec::new();
            for block in arr {
                match block["type"].as_str().unwrap_or_default() {
                    "text" => {
                        if let Some(text) = block["text"].as_str() {
                            parts.push(CanonicalContentPart::Text(text.to_owned()));
                        }
                    }
                    "thinking" => {
                        parts.push(CanonicalContentPart::Thinking {
                            text: block["thinking"].as_str().unwrap_or_default().to_owned(),
                            signature: block["signature"].as_str().map(ToOwned::to_owned),
                        });
                    }
                    "redacted_thinking" => {
                        parts.push(CanonicalContentPart::RedactedThinking {
                            data: block["data"].as_str().unwrap_or_default().to_owned(),
                        });
                    }
                    "image" => {
                        if let Some(src) = block.get("source") {
                            if src["type"].as_str() == Some("url") {
                                if let Some(url) = src["url"].as_str() {
                                    parts.push(CanonicalContentPart::ImageUrl {
                                        url: url.to_owned(),
                                        detail: None,
                                    });
                                }
                            } else if let (Some(mt), Some(data)) =
                                (src["media_type"].as_str(), src["data"].as_str())
                            {
                                parts.push(CanonicalContentPart::ImageBase64 {
                                    media_type: mt.to_owned(),
                                    data: data.to_owned(),
                                });
                            }
                        }
                    }
                    "tool_use" => {
                        let id = block["id"]
                            .as_str()
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| format!("toolu_{}", Uuid::new_v4().simple()));
                        let name = block["name"].as_str().unwrap_or_default().to_owned();
                        let args = block
                            .get("input")
                            .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "{}".to_owned()))
                            .unwrap_or_else(|| "{}".to_owned());
                        parts.push(CanonicalContentPart::ToolCall {
                            id,
                            name,
                            arguments_json: args,
                        });
                    }
                    "tool_result" => {
                        let tool_call_id =
                            block["tool_use_id"].as_str().unwrap_or_default().to_owned();
                        let content = extract_tool_result_text(&block["content"]);
                        let is_error = block["is_error"].as_bool().unwrap_or(false);
                        parts.push(CanonicalContentPart::ToolResult {
                            tool_call_id,
                            content,
                            is_error,
                        });
                    }
                    _ => {}
                }
            }
            parts
        }
        _ => Vec::new(),
    }
}

fn extract_tool_result_text(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[must_use]
pub fn encode_request(req: &CanonicalRequest) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("model".to_owned(), json!(req.model));
    let max_tokens = req.max_tokens.unwrap_or(8192);
    obj.insert("max_tokens".to_owned(), json!(max_tokens));
    obj.insert("stream".to_owned(), json!(req.stream));

    if !req.system.is_empty() {
        let sys: Vec<Value> = req
            .system
            .iter()
            .map(|b| {
                let mut m = serde_json::Map::new();
                m.insert("type".to_owned(), json!("text"));
                m.insert("text".to_owned(), json!(b.text));
                if let Some(cc) = &b.cache_control {
                    m.insert("cache_control".to_owned(), cc.clone());
                }
                Value::Object(m)
            })
            .collect();
        obj.insert("system".to_owned(), Value::Array(sys));
    }

    // Merge consecutive Tool / User messages into valid Anthropic alternating roles.
    let mut msgs: Vec<Value> = Vec::new();
    for m in &req.messages {
        let role = match m.role {
            CanonicalRole::Assistant => "assistant",
            CanonicalRole::User | CanonicalRole::Tool => "user",
        };
        let blocks = encode_content_blocks(&m.parts);
        if blocks.is_empty() {
            continue;
        }
        if let Some(last) = msgs.last_mut()
            && last["role"].as_str() == Some(role)
            && let Some(arr) = last["content"].as_array_mut()
        {
            arr.extend(blocks);
            continue;
        }
        msgs.push(json!({"role": role, "content": blocks}));
    }
    obj.insert("messages".to_owned(), Value::Array(msgs));

    if !req.tools.is_empty() {
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                let mut m = serde_json::Map::new();
                m.insert("name".to_owned(), json!(t.name));
                if let Some(desc) = &t.description {
                    m.insert("description".to_owned(), json!(desc));
                }
                m.insert("input_schema".to_owned(), t.input_schema.clone());
                Value::Object(m)
            })
            .collect();
        obj.insert("tools".to_owned(), Value::Array(tools));
    }

    if let Some(tc) = &req.tool_choice {
        let v = match tc {
            CanonicalToolChoice::Auto => json!({"type": "auto"}),
            CanonicalToolChoice::Any => json!({"type": "any"}),
            CanonicalToolChoice::None => json!({"type": "none"}),
            CanonicalToolChoice::Specific(name) => json!({"type": "tool", "name": name}),
        };
        obj.insert("tool_choice".to_owned(), v);
    }

    if let Some(effort) = &req.reasoning_effort
        && let Some(budget) = effort_to_thinking_budget(effort, Some(max_tokens))
    {
        let needed_max = max_tokens.max(budget.saturating_add(1024));
        obj.insert("max_tokens".to_owned(), json!(needed_max));
        obj.insert(
            "thinking".to_owned(),
            json!({"type": "enabled", "budget_tokens": budget}),
        );
    } else if let Some(temp) = req.temperature {
        obj.insert("temperature".to_owned(), json!(temp));
    }

    if let Some(tp) = req.top_p {
        obj.insert("top_p".to_owned(), json!(tp));
    }
    if !req.stop_sequences.is_empty() {
        obj.insert("stop_sequences".to_owned(), json!(req.stop_sequences));
    }

    Value::Object(obj)
}

fn encode_content_blocks(parts: &[CanonicalContentPart]) -> Vec<Value> {
    let mut blocks = Vec::new();
    for p in parts {
        match p {
            CanonicalContentPart::Text(t) => {
                blocks.push(json!({"type": "text", "text": t}));
            }
            CanonicalContentPart::ImageBase64 { media_type, data } => {
                blocks.push(json!({
                    "type": "image",
                    "source": {"type": "base64", "media_type": media_type, "data": data}
                }));
            }
            CanonicalContentPart::ImageUrl { url, .. } => {
                blocks.push(json!({
                    "type": "image",
                    "source": {"type": "url", "url": url}
                }));
            }
            CanonicalContentPart::Thinking { text, signature } => {
                if let Some(sig) = signature {
                    blocks.push(json!({"type": "thinking", "thinking": text, "signature": sig}));
                } else {
                    // Without a valid Anthropic signature, emit as text fallback only if non-empty.
                    if !text.is_empty() {
                        blocks.push(json!({"type": "text", "text": text}));
                    }
                }
            }
            CanonicalContentPart::RedactedThinking { data } => {
                blocks.push(json!({"type": "redacted_thinking", "data": data}));
            }
            CanonicalContentPart::ToolCall {
                id,
                name,
                arguments_json,
            } => {
                let input: Value = serde_json::from_str(arguments_json)
                    .unwrap_or_else(|_| json!({"raw": arguments_json}));
                blocks.push(json!({"type": "tool_use", "id": id, "name": name, "input": input}));
            }
            CanonicalContentPart::ToolResult {
                tool_call_id,
                content,
                is_error,
            } => {
                blocks.push(json!({
                    "type": "tool_result",
                    "tool_use_id": tool_call_id,
                    "content": content,
                    "is_error": is_error
                }));
            }
        }
    }
    blocks
}

pub fn decode_response(body: &Value) -> Result<CanonicalResponse, CodecError> {
    let id = body["id"]
        .as_str()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("msg_{}", Uuid::new_v4().simple()));
    let model = body["model"].as_str().unwrap_or_default().to_owned();
    let parts = decode_content_blocks(&body["content"]);
    let stop_reason = decode_stop_reason(body["stop_reason"].as_str());
    let usage = CanonicalUsage {
        input_tokens: body
            .pointer("/usage/input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: body
            .pointer("/usage/output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_read_tokens: body
            .pointer("/usage/cache_read_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_write_tokens: body
            .pointer("/usage/cache_creation_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        reasoning_tokens: 0,
    };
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
    let mut content = encode_content_blocks(&resp.parts);
    if content.is_empty() {
        content.push(json!({"type": "text", "text": ""}));
    }
    json!({
        "id": resp.id,
        "type": "message",
        "role": "assistant",
        "model": resp.model,
        "content": content,
        "stop_reason": encode_stop_reason(resp.stop_reason),
        "stop_sequence": Value::Null,
        "usage": {
            "input_tokens": resp.usage.input_tokens,
            "output_tokens": resp.usage.output_tokens,
            "cache_read_input_tokens": resp.usage.cache_read_tokens,
            "cache_creation_input_tokens": resp.usage.cache_write_tokens
        }
    })
}

pub(super) fn decode_stop_reason(raw: Option<&str>) -> CanonicalStopReason {
    match raw {
        Some("tool_use") => CanonicalStopReason::ToolUse,
        Some("max_tokens") => CanonicalStopReason::MaxTokens,
        Some("stop_sequence") => CanonicalStopReason::StopSequence,
        Some("refusal") => CanonicalStopReason::ContentFilter,
        _ => CanonicalStopReason::EndTurn,
    }
}

pub(super) fn encode_stop_reason(reason: CanonicalStopReason) -> &'static str {
    match reason {
        CanonicalStopReason::EndTurn => "end_turn",
        CanonicalStopReason::ToolUse => "tool_use",
        CanonicalStopReason::MaxTokens => "max_tokens",
        CanonicalStopReason::StopSequence => "stop_sequence",
        CanonicalStopReason::ContentFilter => "refusal",
    }
}
