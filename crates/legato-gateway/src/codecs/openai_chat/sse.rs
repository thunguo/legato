use std::collections::HashMap;

use serde_json::{Value, json};
use uuid::Uuid;

use super::{decode_finish_reason, decode_usage, encode_finish_reason};
use crate::ir::{CanonicalStopReason, CanonicalStreamEvent, CanonicalUsage};
use crate::sse::{SseFrame, format_sse};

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
        if frame.event.as_deref() == Some("error")
            || val.get("error").is_some_and(|e| !e.is_null())
        {
            let message = val
                .pointer("/error/message")
                .and_then(Value::as_str)
                .or_else(|| val["error"].as_str())
                .or_else(|| val["message"].as_str())
                .unwrap_or("upstream OpenAI Chat stream error")
                .to_owned();
            self.stopped = true;
            return vec![CanonicalStreamEvent::Error { message }];
        }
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

    pub fn emit_error(&mut self, message: &str) -> Vec<String> {
        if self.finished {
            return Vec::new();
        }
        self.finished = true;
        let payload = json!({
            "error": {
                "message": message,
                "type": "upstream_error"
            }
        });
        vec![format_sse(Some("error"), &payload.to_string())]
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
            CanonicalStreamEvent::Error { message } => {
                out.extend(self.emit_error(message));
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
