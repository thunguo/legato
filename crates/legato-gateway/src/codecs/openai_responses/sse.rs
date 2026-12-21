use std::collections::HashMap;

use serde_json::{Value, json};
use uuid::Uuid;

use super::decode_responses_usage;
use crate::ir::{CanonicalStopReason, CanonicalStreamEvent, CanonicalUsage};
use crate::sse::{SseFrame, format_sse};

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
            "response.failed" | "error" => {
                let message = val
                    .pointer("/response/error/message")
                    .and_then(Value::as_str)
                    .or_else(|| val.pointer("/error/message").and_then(Value::as_str))
                    .or_else(|| val["message"].as_str())
                    .unwrap_or("upstream OpenAI Responses stream error")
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
    active_tools: HashMap<String, ActiveToolItem>,
    active_tool_order: Vec<String>,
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
            active_tools: HashMap::new(),
            active_tool_order: Vec::new(),
            completed_outputs: Vec::new(),
            stop_reason: CanonicalStopReason::EndTurn,
            usage: CanonicalUsage::default(),
        }
    }

    pub fn emit_error(&mut self, message: &str) -> Vec<String> {
        if self.finished {
            return Vec::new();
        }
        self.finished = true;
        let payload = json!({
            "type": "response.failed",
            "response": {
                "id": self.response_id,
                "object": "response",
                "status": "failed",
                "model": self.model,
                "error": {
                    "code": "upstream_error",
                    "message": message
                }
            }
        });
        vec![Self::emit("response.failed", payload)]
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

    fn close_non_tool_active(&mut self, out: &mut Vec<String>) {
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
    }

    fn close_all_active(&mut self, out: &mut Vec<String>) {
        self.close_non_tool_active(out);
        for call_id in self.active_tool_order.drain(..) {
            if let Some(tc) = self.active_tools.remove(&call_id) {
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
                self.close_non_tool_active(&mut out);
                self.stop_reason = CanonicalStopReason::ToolUse;
                if !self.active_tools.contains_key(id) {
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
                                "name": name,
                                "arguments": ""
                            }
                        }),
                    ));
                    self.active_tools.insert(
                        id.clone(),
                        ActiveToolItem {
                            output_index: idx,
                            item_id,
                            call_id: id.clone(),
                            name: name.clone(),
                            arguments: String::new(),
                        },
                    );
                    self.active_tool_order.push(id.clone());
                }
            }
            CanonicalStreamEvent::ToolCallArgsDelta {
                id,
                arguments_delta,
            } => {
                if arguments_delta.is_empty() {
                    return out;
                }
                self.ensure_started(&mut out);
                if !self.active_tools.contains_key(id) {
                    self.close_non_tool_active(&mut out);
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
                                "name": "tool",
                                "arguments": ""
                            }
                        }),
                    ));
                    self.active_tools.insert(
                        id.clone(),
                        ActiveToolItem {
                            output_index: idx,
                            item_id,
                            call_id: id.clone(),
                            name: "tool".to_owned(),
                            arguments: String::new(),
                        },
                    );
                    self.active_tool_order.push(id.clone());
                }
                if let Some(tc) = self.active_tools.get_mut(id) {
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
            CanonicalStreamEvent::Error { message } => {
                out.extend(self.emit_error(message));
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
