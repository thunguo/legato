use serde_json::{Value, json};
use uuid::Uuid;

use super::{decode_stop_reason, encode_stop_reason};
use crate::ir::{CanonicalStopReason, CanonicalStreamEvent, CanonicalUsage};
use crate::sse::{SseFrame, format_sse};

#[derive(Debug)]
pub struct AnthropicSseDecoder {
    model: String,
    active_tool_ids: std::collections::HashMap<usize, String>,
    stopped: bool,
}

impl AnthropicSseDecoder {
    #[must_use]
    pub fn new(model: String) -> Self {
        Self {
            model,
            active_tool_ids: std::collections::HashMap::new(),
            stopped: false,
        }
    }

    pub fn push_frame(&mut self, frame: &SseFrame) -> Vec<CanonicalStreamEvent> {
        let Ok(val) = serde_json::from_str::<Value>(&frame.data) else {
            return Vec::new();
        };
        let ev_type = frame
            .event
            .as_deref()
            .or_else(|| val["type"].as_str())
            .unwrap_or_default();
        let mut out = Vec::new();
        match ev_type {
            "message_start" => {
                let id = val
                    .pointer("/message/id")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("msg_{}", Uuid::new_v4().simple()));
                let model = val
                    .pointer("/message/model")
                    .and_then(Value::as_str)
                    .unwrap_or(&self.model)
                    .to_owned();
                let input_tokens = val
                    .pointer("/message/usage/input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                out.push(CanonicalStreamEvent::MessageStart {
                    id,
                    model,
                    input_tokens,
                });
            }
            "content_block_start" => {
                let idx = val["index"].as_u64().unwrap_or(0) as usize;
                let block = &val["content_block"];
                match block["type"].as_str().unwrap_or_default() {
                    "tool_use" => {
                        let id = block["id"]
                            .as_str()
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| format!("toolu_{}", Uuid::new_v4().simple()));
                        let name = block["name"].as_str().unwrap_or_default().to_owned();
                        self.active_tool_ids.insert(idx, id.clone());
                        out.push(CanonicalStreamEvent::ToolCallStart { id, name });
                    }
                    "redacted_thinking" => {
                        let data = block["data"].as_str().unwrap_or_default().to_owned();
                        out.push(CanonicalStreamEvent::RedactedThinking { data });
                    }
                    "text" => {
                        if let Some(t) = block["text"].as_str()
                            && !t.is_empty()
                        {
                            out.push(CanonicalStreamEvent::TextDelta { text: t.to_owned() });
                        }
                    }
                    "thinking" => {
                        if let Some(t) = block["thinking"].as_str()
                            && !t.is_empty()
                        {
                            out.push(CanonicalStreamEvent::ThinkingDelta { text: t.to_owned() });
                        }
                    }
                    _ => {}
                }
            }
            "content_block_delta" => {
                let idx = val["index"].as_u64().unwrap_or(0) as usize;
                let delta = &val["delta"];
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        if let Some(text) = delta["text"].as_str() {
                            out.push(CanonicalStreamEvent::TextDelta {
                                text: text.to_owned(),
                            });
                        }
                    }
                    "thinking_delta" => {
                        if let Some(text) = delta["thinking"].as_str() {
                            out.push(CanonicalStreamEvent::ThinkingDelta {
                                text: text.to_owned(),
                            });
                        }
                    }
                    "signature_delta" => {
                        if let Some(sig) = delta["signature"].as_str() {
                            out.push(CanonicalStreamEvent::ThinkingSignatureDelta {
                                signature: sig.to_owned(),
                            });
                        }
                    }
                    "input_json_delta" => {
                        if let Some(partial) = delta["partial_json"].as_str()
                            && let Some(id) = self.active_tool_ids.get(&idx)
                        {
                            out.push(CanonicalStreamEvent::ToolCallArgsDelta {
                                id: id.clone(),
                                arguments_delta: partial.to_owned(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let idx = val["index"].as_u64().unwrap_or(0) as usize;
                self.active_tool_ids.remove(&idx);
            }
            "message_delta" => {
                let stop_reason =
                    decode_stop_reason(val.pointer("/delta/stop_reason").and_then(Value::as_str));
                let usage = val.get("usage").map(|u| CanonicalUsage {
                    input_tokens: u["input_tokens"].as_u64().unwrap_or(0),
                    output_tokens: u["output_tokens"].as_u64().unwrap_or(0),
                    cache_read_tokens: u["cache_read_input_tokens"].as_u64().unwrap_or(0),
                    cache_write_tokens: u["cache_creation_input_tokens"].as_u64().unwrap_or(0),
                    reasoning_tokens: 0,
                });
                out.push(CanonicalStreamEvent::MessageDelta { stop_reason, usage });
            }
            "message_stop" => {
                self.stopped = true;
                out.push(CanonicalStreamEvent::MessageStop);
            }
            "error" => {
                let message = val
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .or_else(|| val["message"].as_str())
                    .unwrap_or("upstream Anthropic stream error")
                    .to_owned();
                self.stopped = true;
                out.push(CanonicalStreamEvent::Error { message });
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum ActiveAnthropicBlock {
    Text,
    Thinking,
}

/// Stateful Anthropic SSE encoder guaranteeing valid block lifecycle transitions,
/// safe handling of interleaved/parallel tool_use + redacted_thinking, and clean finish states.
#[derive(Debug)]
pub struct AnthropicSseEncoder {
    model: String,
    started: bool,
    finished: bool,
    next_index: usize,
    active_block: Option<(usize, ActiveAnthropicBlock)>,
    known_tool_names: std::collections::HashMap<String, String>,
    open_tools: std::collections::HashMap<String, usize>,
    open_tool_order: Vec<String>,
    saw_tool_call: bool,
    last_stop_reason: Option<CanonicalStopReason>,
    usage: CanonicalUsage,
}

impl AnthropicSseEncoder {
    #[must_use]
    pub fn new(model: String) -> Self {
        Self {
            model,
            started: false,
            finished: false,
            next_index: 0,
            active_block: None,
            known_tool_names: std::collections::HashMap::new(),
            open_tools: std::collections::HashMap::new(),
            open_tool_order: Vec::new(),
            saw_tool_call: false,
            last_stop_reason: None,
            usage: CanonicalUsage::default(),
        }
    }

    fn ensure_started(&mut self, id: Option<&str>, model: Option<&str>, out: &mut Vec<String>) {
        if self.started {
            return;
        }
        self.started = true;
        let msg_id = id
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("msg_{}", Uuid::new_v4().simple()));
        let mdl = model.unwrap_or(&self.model).to_owned();
        let payload = json!({
            "type": "message_start",
            "message": {
                "id": msg_id,
                "type": "message",
                "role": "assistant",
                "model": mdl,
                "content": [],
                "stop_reason": Value::Null,
                "stop_sequence": Value::Null,
                "usage": {
                    "input_tokens": self.usage.input_tokens,
                    "output_tokens": 0
                }
            }
        });
        out.push(format_sse(Some("message_start"), &payload.to_string()));
    }

    fn close_non_tool_block(&mut self, out: &mut Vec<String>) {
        if let Some((idx, _)) = self.active_block.take() {
            let payload = json!({"type": "content_block_stop", "index": idx});
            out.push(format_sse(Some("content_block_stop"), &payload.to_string()));
        }
    }

    fn close_open_tools(&mut self, out: &mut Vec<String>) {
        for id in self.open_tool_order.drain(..) {
            if let Some(idx) = self.open_tools.remove(&id) {
                let payload = json!({"type": "content_block_stop", "index": idx});
                out.push(format_sse(Some("content_block_stop"), &payload.to_string()));
            }
        }
    }

    fn close_active_block(&mut self, out: &mut Vec<String>) {
        self.close_non_tool_block(out);
        self.close_open_tools(out);
    }

    fn open_block(
        &mut self,
        kind: ActiveAnthropicBlock,
        start_block: Value,
        out: &mut Vec<String>,
    ) -> usize {
        self.close_active_block(out);
        let idx = self.next_index;
        self.next_index = self.next_index.saturating_add(1);
        let payload = json!({
            "type": "content_block_start",
            "index": idx,
            "content_block": start_block
        });
        out.push(format_sse(
            Some("content_block_start"),
            &payload.to_string(),
        ));
        self.active_block = Some((idx, kind));
        idx
    }

    fn open_tool_block(&mut self, id: &str, name: &str, out: &mut Vec<String>) -> usize {
        self.close_non_tool_block(out);
        if let Some(&idx) = self.open_tools.get(id) {
            return idx;
        }
        let idx = self.next_index;
        self.next_index = self.next_index.saturating_add(1);
        let payload = json!({
            "type": "content_block_start",
            "index": idx,
            "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}
        });
        out.push(format_sse(
            Some("content_block_start"),
            &payload.to_string(),
        ));
        self.open_tools.insert(id.to_owned(), idx);
        self.open_tool_order.push(id.to_owned());
        idx
    }

    pub fn emit_error(&mut self, message: &str) -> Vec<String> {
        if self.finished {
            return Vec::new();
        }
        self.finished = true;
        let payload = json!({
            "type": "error",
            "error": {
                "type": "api_error",
                "message": message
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
                self.usage.input_tokens = *input_tokens;
                self.ensure_started(Some(id), Some(model), &mut out);
            }
            CanonicalStreamEvent::TextDelta { text } => {
                if text.is_empty() {
                    return out;
                }
                self.ensure_started(None, None, &mut out);
                let idx = match &self.active_block {
                    Some((i, ActiveAnthropicBlock::Text)) => *i,
                    _ => self.open_block(
                        ActiveAnthropicBlock::Text,
                        json!({"type": "text", "text": ""}),
                        &mut out,
                    ),
                };
                let payload = json!({
                    "type": "content_block_delta",
                    "index": idx,
                    "delta": {"type": "text_delta", "text": text}
                });
                out.push(format_sse(
                    Some("content_block_delta"),
                    &payload.to_string(),
                ));
            }
            CanonicalStreamEvent::ThinkingDelta { text } => {
                if text.is_empty() {
                    return out;
                }
                self.ensure_started(None, None, &mut out);
                let idx = match &self.active_block {
                    Some((i, ActiveAnthropicBlock::Thinking)) => *i,
                    _ => self.open_block(
                        ActiveAnthropicBlock::Thinking,
                        json!({"type": "thinking", "thinking": ""}),
                        &mut out,
                    ),
                };
                let payload = json!({
                    "type": "content_block_delta",
                    "index": idx,
                    "delta": {"type": "thinking_delta", "thinking": text}
                });
                out.push(format_sse(
                    Some("content_block_delta"),
                    &payload.to_string(),
                ));
            }
            CanonicalStreamEvent::ThinkingSignatureDelta { signature } => {
                self.ensure_started(None, None, &mut out);
                if let Some((idx, ActiveAnthropicBlock::Thinking)) = &self.active_block {
                    let payload = json!({
                        "type": "content_block_delta",
                        "index": *idx,
                        "delta": {"type": "signature_delta", "signature": signature}
                    });
                    out.push(format_sse(
                        Some("content_block_delta"),
                        &payload.to_string(),
                    ));
                }
            }
            CanonicalStreamEvent::RedactedThinking { data } => {
                self.ensure_started(None, None, &mut out);
                self.close_active_block(&mut out);
                let idx = self.next_index;
                self.next_index = self.next_index.saturating_add(1);
                let start = json!({
                    "type": "content_block_start",
                    "index": idx,
                    "content_block": {"type": "redacted_thinking", "data": data}
                });
                let stop = json!({"type": "content_block_stop", "index": idx});
                out.push(format_sse(Some("content_block_start"), &start.to_string()));
                out.push(format_sse(Some("content_block_stop"), &stop.to_string()));
            }
            CanonicalStreamEvent::ToolCallStart { id, name } => {
                self.ensure_started(None, None, &mut out);
                self.saw_tool_call = true;
                self.known_tool_names.insert(id.clone(), name.clone());
                self.open_tool_block(id, name, &mut out);
            }
            CanonicalStreamEvent::ToolCallArgsDelta {
                id,
                arguments_delta,
            } => {
                if arguments_delta.is_empty() {
                    return out;
                }
                self.ensure_started(None, None, &mut out);
                let idx = if let Some(&existing_idx) = self.open_tools.get(id) {
                    existing_idx
                } else {
                    self.saw_tool_call = true;
                    let resolved_name = self
                        .known_tool_names
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| "tool".to_owned());
                    self.open_tool_block(id, &resolved_name, &mut out)
                };
                let payload = json!({
                    "type": "content_block_delta",
                    "index": idx,
                    "delta": {"type": "input_json_delta", "partial_json": arguments_delta}
                });
                out.push(format_sse(
                    Some("content_block_delta"),
                    &payload.to_string(),
                ));
            }
            CanonicalStreamEvent::UsageUpdate(u) => {
                if u.input_tokens > 0 {
                    self.usage.input_tokens = u.input_tokens;
                }
                if u.output_tokens > 0 {
                    self.usage.output_tokens = u.output_tokens;
                }
                if u.cache_read_tokens > 0 {
                    self.usage.cache_read_tokens = u.cache_read_tokens;
                }
                if u.cache_write_tokens > 0 {
                    self.usage.cache_write_tokens = u.cache_write_tokens;
                }
            }
            CanonicalStreamEvent::MessageDelta { stop_reason, usage } => {
                self.ensure_started(None, None, &mut out);
                if let Some(u) = usage {
                    if u.output_tokens > 0 {
                        self.usage.output_tokens = u.output_tokens;
                    }
                    if u.input_tokens > 0 {
                        self.usage.input_tokens = u.input_tokens;
                    }
                }
                self.last_stop_reason = Some(*stop_reason);
            }
            CanonicalStreamEvent::Error { message } => {
                out.extend(self.emit_error(message));
            }
            CanonicalStreamEvent::MessageStop => {
                out.extend(self.finish());
            }
        }
        out
    }

    pub fn finish(&mut self) -> Vec<String> {
        if self.finished {
            return Vec::new();
        }
        self.finished = true;
        let mut out = Vec::new();
        self.ensure_started(None, None, &mut out);
        self.close_active_block(&mut out);
        let reason = match self.last_stop_reason {
            Some(CanonicalStopReason::ToolUse) if !self.saw_tool_call => {
                // Guard empty tool_calls finish state cleanly.
                CanonicalStopReason::EndTurn
            }
            Some(r) => r,
            None if self.saw_tool_call => CanonicalStopReason::ToolUse,
            None => CanonicalStopReason::EndTurn,
        };
        let delta = json!({
            "type": "message_delta",
            "delta": {"stop_reason": encode_stop_reason(reason), "stop_sequence": Value::Null},
            "usage": {"output_tokens": self.usage.output_tokens}
        });
        out.push(format_sse(Some("message_delta"), &delta.to_string()));
        out.push(format_sse(
            Some("message_stop"),
            &json!({"type": "message_stop"}).to_string(),
        ));
        out
    }
}
