mod sse;

pub use self::sse::{OpenAiResponsesSseDecoder, OpenAiResponsesSseEncoder};

use serde_json::{Value, json};
use uuid::Uuid;

use crate::codecs::CodecError;
use crate::ir::{
    CanonicalContentPart, CanonicalMessage, CanonicalRequest, CanonicalResponse, CanonicalRole,
    CanonicalStopReason, CanonicalSystemBlock, CanonicalTool, CanonicalToolChoice, CanonicalUsage,
};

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

pub(super) fn decode_responses_usage(u: &Value) -> CanonicalUsage {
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
