use serde_json::{Value, json};
use uuid::Uuid;

use crate::codecs::CodecError;
use crate::ir::{
    CanonicalContentPart, CanonicalMessage, CanonicalRequest, CanonicalResponse, CanonicalRole,
    CanonicalStopReason, CanonicalStreamEvent, CanonicalSystemBlock, CanonicalTool, CanonicalUsage,
};
use crate::sse::{SseFrame, format_sse};

pub fn decode_request(body: &Value) -> Result<CanonicalRequest, CodecError> {
    let model = body["model"].as_str().unwrap_or_default().to_owned();
    let mut system = Vec::new();
    if let Some(parts) = body
        .pointer("/systemInstruction/parts")
        .or_else(|| body.pointer("/system_instruction/parts"))
        .and_then(Value::as_array)
    {
        for p in parts {
            if let Some(t) = p["text"].as_str()
                && !t.is_empty()
            {
                system.push(CanonicalSystemBlock {
                    text: t.to_owned(),
                    cache_control: None,
                });
            }
        }
    }

    let mut messages = Vec::new();
    if let Some(contents) = body["contents"].as_array() {
        for c in contents {
            let role = match c["role"].as_str() {
                Some("model") | Some("assistant") => CanonicalRole::Assistant,
                _ => CanonicalRole::User,
            };
            let mut parts = Vec::new();
            if let Some(raw_parts) = c["parts"].as_array() {
                for p in raw_parts {
                    if let Some(t) = p["text"].as_str() {
                        if p["thought"].as_bool() == Some(true) {
                            parts.push(CanonicalContentPart::Thinking {
                                text: t.to_owned(),
                                signature: None,
                            });
                        } else {
                            parts.push(CanonicalContentPart::Text(t.to_owned()));
                        }
                    } else if let Some(fc) = p.get("functionCall") {
                        let name = fc["name"].as_str().unwrap_or_default().to_owned();
                        let args = fc
                            .get("args")
                            .map(|a| serde_json::to_string(a).unwrap_or_else(|_| "{}".to_owned()))
                            .unwrap_or_else(|| "{}".to_owned());
                        parts.push(CanonicalContentPart::ToolCall {
                            id: format!("call_{}", Uuid::new_v4().simple()),
                            name,
                            arguments_json: args,
                        });
                    } else if let Some(fr) = p.get("functionResponse") {
                        let name = fr["name"].as_str().unwrap_or_default().to_owned();
                        let content = fr.get("response").map(Value::to_string).unwrap_or_default();
                        parts.push(CanonicalContentPart::ToolResult {
                            tool_call_id: name,
                            content,
                            is_error: false,
                        });
                    } else if let Some(inline) = p.get("inlineData")
                        && let (Some(mt), Some(data)) =
                            (inline["mimeType"].as_str(), inline["data"].as_str())
                    {
                        parts.push(CanonicalContentPart::ImageBase64 {
                            media_type: mt.to_owned(),
                            data: data.to_owned(),
                        });
                    }
                }
            }
            if !parts.is_empty() {
                messages.push(CanonicalMessage { role, parts });
            }
        }
    }

    let mut tools = Vec::new();
    if let Some(raw_tools) = body["tools"].as_array() {
        for group in raw_tools {
            if let Some(decls) = group["functionDeclarations"].as_array() {
                for d in decls {
                    if let Some(name) = d["name"].as_str() {
                        tools.push(CanonicalTool {
                            name: name.to_owned(),
                            description: d["description"].as_str().map(ToOwned::to_owned),
                            input_schema: d
                                .get("parameters")
                                .cloned()
                                .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                        });
                    }
                }
            }
        }
    }

    let gen_cfg = &body["generationConfig"];
    Ok(CanonicalRequest {
        model,
        system,
        messages,
        tools,
        tool_choice: None,
        max_tokens: gen_cfg["maxOutputTokens"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok()),
        temperature: gen_cfg["temperature"].as_f64(),
        top_p: gen_cfg["topP"].as_f64(),
        stop_sequences: gen_cfg["stopSequences"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        stream: false,
        reasoning_effort: None,
    })
}

#[must_use]
pub fn encode_request(req: &CanonicalRequest) -> Value {
    let mut obj = serde_json::Map::new();
    if !req.system.is_empty() {
        let joined = req
            .system
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        obj.insert(
            "systemInstruction".to_owned(),
            json!({"parts": [{"text": joined}]}),
        );
    }

    let mut contents = Vec::new();
    for m in &req.messages {
        let role = match m.role {
            CanonicalRole::Assistant => "model",
            CanonicalRole::User | CanonicalRole::Tool => "user",
        };
        let mut parts = Vec::new();
        for p in &m.parts {
            match p {
                CanonicalContentPart::Text(t) => parts.push(json!({"text": t})),
                CanonicalContentPart::ImageBase64 { media_type, data } => {
                    parts.push(json!({"inlineData": {"mimeType": media_type, "data": data}}));
                }
                CanonicalContentPart::ToolCall {
                    name,
                    arguments_json,
                    ..
                } => {
                    let args: Value =
                        serde_json::from_str(arguments_json).unwrap_or_else(|_| json!({}));
                    parts.push(json!({"functionCall": {"name": name, "args": args}}));
                }
                CanonicalContentPart::ToolResult {
                    tool_call_id,
                    content,
                    ..
                } => {
                    parts.push(json!({
                        "functionResponse": {
                            "name": tool_call_id,
                            "response": {"content": content}
                        }
                    }));
                }
                _ => {}
            }
        }
        if !parts.is_empty() {
            contents.push(json!({"role": role, "parts": parts}));
        }
    }
    obj.insert("contents".to_owned(), Value::Array(contents));

    if !req.tools.is_empty() {
        let decls: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                let mut d = serde_json::Map::new();
                d.insert("name".to_owned(), json!(t.name));
                if let Some(desc) = &t.description {
                    d.insert("description".to_owned(), json!(desc));
                }
                d.insert("parameters".to_owned(), t.input_schema.clone());
                Value::Object(d)
            })
            .collect();
        obj.insert("tools".to_owned(), json!([{"functionDeclarations": decls}]));
    }

    let mut gen_cfg = serde_json::Map::new();
    if let Some(max) = req.max_tokens {
        gen_cfg.insert("maxOutputTokens".to_owned(), json!(max));
    }
    if let Some(temp) = req.temperature {
        gen_cfg.insert("temperature".to_owned(), json!(temp));
    }
    if let Some(tp) = req.top_p {
        gen_cfg.insert("topP".to_owned(), json!(tp));
    }
    if !req.stop_sequences.is_empty() {
        gen_cfg.insert("stopSequences".to_owned(), json!(req.stop_sequences));
    }
    if !gen_cfg.is_empty() {
        obj.insert("generationConfig".to_owned(), Value::Object(gen_cfg));
    }

    Value::Object(obj)
}

pub fn decode_response(body: &Value) -> Result<CanonicalResponse, CodecError> {
    let mut parts = Vec::new();
    let mut saw_tool = false;
    let cand = body.pointer("/candidates/0");
    if let Some(raw_parts) = cand
        .and_then(|c| c.pointer("/content/parts"))
        .and_then(Value::as_array)
    {
        for p in raw_parts {
            if let Some(t) = p["text"].as_str() {
                if p["thought"].as_bool() == Some(true) {
                    parts.push(CanonicalContentPart::Thinking {
                        text: t.to_owned(),
                        signature: None,
                    });
                } else {
                    parts.push(CanonicalContentPart::Text(t.to_owned()));
                }
            } else if let Some(fc) = p.get("functionCall") {
                saw_tool = true;
                let name = fc["name"].as_str().unwrap_or_default().to_owned();
                let args = fc
                    .get("args")
                    .map(|a| serde_json::to_string(a).unwrap_or_else(|_| "{}".to_owned()))
                    .unwrap_or_else(|| "{}".to_owned());
                parts.push(CanonicalContentPart::ToolCall {
                    id: format!("call_{}", Uuid::new_v4().simple()),
                    name,
                    arguments_json: args,
                });
            }
        }
    }
    let finish = cand.and_then(|c| c["finishReason"].as_str());
    let stop_reason = if saw_tool {
        CanonicalStopReason::ToolUse
    } else if finish == Some("MAX_TOKENS") {
        CanonicalStopReason::MaxTokens
    } else if finish == Some("SAFETY") {
        CanonicalStopReason::ContentFilter
    } else {
        CanonicalStopReason::EndTurn
    };
    let usage = decode_gemini_usage(&body["usageMetadata"]);
    Ok(CanonicalResponse {
        id: format!("gem_{}", Uuid::new_v4().simple()),
        model: body["modelVersion"].as_str().unwrap_or_default().to_owned(),
        parts,
        stop_reason,
        usage,
    })
}

fn decode_gemini_usage(u: &Value) -> CanonicalUsage {
    CanonicalUsage {
        input_tokens: u["promptTokenCount"].as_u64().unwrap_or(0),
        output_tokens: u["candidatesTokenCount"].as_u64().unwrap_or(0),
        cache_read_tokens: u["cachedContentTokenCount"].as_u64().unwrap_or(0),
        cache_write_tokens: 0,
        reasoning_tokens: u["thoughtsTokenCount"].as_u64().unwrap_or(0),
    }
}

#[must_use]
pub fn encode_response(resp: &CanonicalResponse) -> Value {
    let mut parts = Vec::new();
    for p in &resp.parts {
        match p {
            CanonicalContentPart::Thinking { text, .. } => {
                parts.push(json!({"text": text, "thought": true}));
            }
            CanonicalContentPart::Text(t) => parts.push(json!({"text": t})),
            CanonicalContentPart::ToolCall {
                name,
                arguments_json,
                ..
            } => {
                let args: Value =
                    serde_json::from_str(arguments_json).unwrap_or_else(|_| json!({}));
                parts.push(json!({"functionCall": {"name": name, "args": args}}));
            }
            _ => {}
        }
    }
    json!({
        "candidates": [{
            "content": {"role": "model", "parts": parts},
            "finishReason": match resp.stop_reason {
                CanonicalStopReason::MaxTokens => "MAX_TOKENS",
                CanonicalStopReason::ContentFilter => "SAFETY",
                _ => "STOP"
            }
        }],
        "usageMetadata": {
            "promptTokenCount": resp.usage.input_tokens,
            "candidatesTokenCount": resp.usage.output_tokens,
            "totalTokenCount": resp.usage.input_tokens + resp.usage.output_tokens
        }
    })
}

#[derive(Debug)]
pub struct GeminiSseDecoder {
    model: String,
    started: bool,
    stopped: bool,
}

impl GeminiSseDecoder {
    #[must_use]
    pub fn new(model: String) -> Self {
        Self {
            model,
            started: false,
            stopped: false,
        }
    }

    pub fn push_frame(&mut self, frame: &SseFrame) -> Vec<CanonicalStreamEvent> {
        let Ok(val) = serde_json::from_str::<Value>(frame.data.trim()) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if !self.started {
            self.started = true;
            out.push(CanonicalStreamEvent::MessageStart {
                id: format!("gem_{}", Uuid::new_v4().simple()),
                model: val["modelVersion"]
                    .as_str()
                    .unwrap_or(&self.model)
                    .to_owned(),
                input_tokens: val
                    .pointer("/usageMetadata/promptTokenCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            });
        }
        let mut saw_tool = false;
        if let Some(parts) = val
            .pointer("/candidates/0/content/parts")
            .and_then(Value::as_array)
        {
            for p in parts {
                if let Some(t) = p["text"].as_str() {
                    if p["thought"].as_bool() == Some(true) {
                        out.push(CanonicalStreamEvent::ThinkingDelta { text: t.to_owned() });
                    } else if !t.is_empty() {
                        out.push(CanonicalStreamEvent::TextDelta { text: t.to_owned() });
                    }
                } else if let Some(fc) = p.get("functionCall") {
                    saw_tool = true;
                    let id = format!("call_{}", Uuid::new_v4().simple());
                    let name = fc["name"].as_str().unwrap_or_default().to_owned();
                    let args = fc
                        .get("args")
                        .map(|a| serde_json::to_string(a).unwrap_or_else(|_| "{}".to_owned()))
                        .unwrap_or_else(|| "{}".to_owned());
                    out.push(CanonicalStreamEvent::ToolCallStart {
                        id: id.clone(),
                        name,
                    });
                    out.push(CanonicalStreamEvent::ToolCallArgsDelta {
                        id,
                        arguments_delta: args,
                    });
                }
            }
        }
        if let Some(u) = val.get("usageMetadata").filter(|v| v.is_object()) {
            out.push(CanonicalStreamEvent::UsageUpdate(decode_gemini_usage(u)));
        }
        if let Some(reason) = val
            .pointer("/candidates/0/finishReason")
            .and_then(Value::as_str)
        {
            let stop_reason = if saw_tool {
                CanonicalStopReason::ToolUse
            } else if reason == "MAX_TOKENS" {
                CanonicalStopReason::MaxTokens
            } else {
                CanonicalStopReason::EndTurn
            };
            out.push(CanonicalStreamEvent::MessageDelta {
                stop_reason,
                usage: None,
            });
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
pub struct GeminiSseEncoder {
    finished: bool,
    active_tool: Option<(String, String)>,
    usage: CanonicalUsage,
}

impl GeminiSseEncoder {
    #[must_use]
    pub fn new(_model: String) -> Self {
        Self {
            finished: false,
            active_tool: None,
            usage: CanonicalUsage::default(),
        }
    }

    fn flush_tool(&mut self, out: &mut Vec<String>) {
        if let Some((name, args_buf)) = self.active_tool.take() {
            let args: Value = serde_json::from_str(&args_buf).unwrap_or_else(|_| json!({}));
            let chunk = json!({
                "candidates": [{
                    "content": {"role": "model", "parts": [{"functionCall": {"name": name, "args": args}}]}
                }]
            });
            out.push(format_sse(None, &chunk.to_string()));
        }
    }

    pub fn push_event(&mut self, ev: &CanonicalStreamEvent) -> Vec<String> {
        if self.finished {
            return Vec::new();
        }
        let mut out = Vec::new();
        match ev {
            CanonicalStreamEvent::TextDelta { text } if !text.is_empty() => {
                self.flush_tool(&mut out);
                let chunk = json!({
                    "candidates": [{"content": {"role": "model", "parts": [{"text": text}]}}]
                });
                out.push(format_sse(None, &chunk.to_string()));
            }
            CanonicalStreamEvent::ThinkingDelta { text } if !text.is_empty() => {
                let chunk = json!({
                    "candidates": [{"content": {"role": "model", "parts": [{"text": text, "thought": true}]}}]
                });
                out.push(format_sse(None, &chunk.to_string()));
            }
            CanonicalStreamEvent::ToolCallStart { name, .. } => {
                self.flush_tool(&mut out);
                self.active_tool = Some((name.clone(), String::new()));
            }
            CanonicalStreamEvent::ToolCallArgsDelta {
                arguments_delta, ..
            } => {
                if let Some((_, buf)) = self.active_tool.as_mut() {
                    buf.push_str(arguments_delta);
                }
            }
            CanonicalStreamEvent::UsageUpdate(u) => {
                self.usage = *u;
            }
            CanonicalStreamEvent::MessageStop => {
                out.extend(self.finish());
            }
            _ => {}
        }
        out
    }

    pub fn finish(&mut self) -> Vec<String> {
        if self.finished {
            return Vec::new();
        }
        self.finished = true;
        let mut out = Vec::new();
        self.flush_tool(&mut out);
        let done = json!({
            "candidates": [{
                "content": {"role": "model", "parts": []},
                "finishReason": "STOP"
            }],
            "usageMetadata": {
                "promptTokenCount": self.usage.input_tokens,
                "candidatesTokenCount": self.usage.output_tokens,
                "totalTokenCount": self.usage.input_tokens + self.usage.output_tokens
            }
        });
        out.push(format_sse(None, &done.to_string()));
        out
    }
}
