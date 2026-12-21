pub mod anthropic;
pub mod gemini;
pub mod openai_chat;
pub mod openai_responses;

use serde_json::Value;

use crate::ir::{CanonicalRequest, CanonicalResponse, CanonicalStreamEvent, WireProtocol};
use crate::sse::SseFrame;

#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    #[error("invalid request payload: {0}")]
    InvalidRequest(String),
    #[error("invalid upstream payload: {0}")]
    InvalidUpstream(String),
}

/// Decode an inbound client JSON request into the Canonical IR.
pub fn decode_request(
    protocol: WireProtocol,
    body: &Value,
) -> Result<CanonicalRequest, CodecError> {
    match protocol {
        WireProtocol::Anthropic => anthropic::decode_request(body),
        WireProtocol::OpenAiChat => openai_chat::decode_request(body),
        WireProtocol::OpenAiResponses => openai_responses::decode_request(body),
        WireProtocol::Gemini => gemini::decode_request(body),
    }
}

/// Encode a CanonicalRequest into the target upstream wire protocol JSON body.
#[must_use]
pub fn encode_request(protocol: WireProtocol, req: &CanonicalRequest) -> Value {
    match protocol {
        WireProtocol::Anthropic => anthropic::encode_request(req),
        WireProtocol::OpenAiChat => openai_chat::encode_request(req),
        WireProtocol::OpenAiResponses => openai_responses::encode_request(req),
        WireProtocol::Gemini => gemini::encode_request(req),
    }
}

/// Decode a non-streaming upstream JSON response into the Canonical IR.
pub fn decode_response(
    protocol: WireProtocol,
    body: &Value,
) -> Result<CanonicalResponse, CodecError> {
    match protocol {
        WireProtocol::Anthropic => anthropic::decode_response(body),
        WireProtocol::OpenAiChat => openai_chat::decode_response(body),
        WireProtocol::OpenAiResponses => openai_responses::decode_response(body),
        WireProtocol::Gemini => gemini::decode_response(body),
    }
}

/// Encode a non-streaming CanonicalResponse into the downstream client wire protocol JSON.
#[must_use]
pub fn encode_response(protocol: WireProtocol, resp: &CanonicalResponse) -> Value {
    match protocol {
        WireProtocol::Anthropic => anthropic::encode_response(resp),
        WireProtocol::OpenAiChat => openai_chat::encode_response(resp),
        WireProtocol::OpenAiResponses => openai_responses::encode_response(resp),
        WireProtocol::Gemini => gemini::encode_response(resp),
    }
}

/// Stateful upstream SSE frame decoder producing CanonicalStreamEvents.
#[derive(Debug)]
pub enum StreamDecoder {
    Anthropic(anthropic::AnthropicSseDecoder),
    OpenAiChat(openai_chat::OpenAiChatSseDecoder),
    OpenAiResponses(openai_responses::OpenAiResponsesSseDecoder),
    Gemini(gemini::GeminiSseDecoder),
}

impl StreamDecoder {
    #[must_use]
    pub fn new(protocol: WireProtocol, model: String) -> Self {
        match protocol {
            WireProtocol::Anthropic => Self::Anthropic(anthropic::AnthropicSseDecoder::new(model)),
            WireProtocol::OpenAiChat => {
                Self::OpenAiChat(openai_chat::OpenAiChatSseDecoder::new(model))
            }
            WireProtocol::OpenAiResponses => {
                Self::OpenAiResponses(openai_responses::OpenAiResponsesSseDecoder::new(model))
            }
            WireProtocol::Gemini => Self::Gemini(gemini::GeminiSseDecoder::new(model)),
        }
    }

    pub fn push_frame(&mut self, frame: &SseFrame) -> Vec<CanonicalStreamEvent> {
        match self {
            Self::Anthropic(d) => d.push_frame(frame),
            Self::OpenAiChat(d) => d.push_frame(frame),
            Self::OpenAiResponses(d) => d.push_frame(frame),
            Self::Gemini(d) => d.push_frame(frame),
        }
    }

    pub fn finish(&mut self) -> Vec<CanonicalStreamEvent> {
        match self {
            Self::Anthropic(d) => d.finish(),
            Self::OpenAiChat(d) => d.finish(),
            Self::OpenAiResponses(d) => d.finish(),
            Self::Gemini(d) => d.finish(),
        }
    }
}

/// Stateful downstream SSE encoder consuming CanonicalStreamEvents and emitting raw SSE strings.
#[derive(Debug)]
pub enum StreamEncoder {
    Anthropic(anthropic::AnthropicSseEncoder),
    OpenAiChat(openai_chat::OpenAiChatSseEncoder),
    OpenAiResponses(openai_responses::OpenAiResponsesSseEncoder),
    Gemini(gemini::GeminiSseEncoder),
}

impl StreamEncoder {
    #[must_use]
    pub fn new(protocol: WireProtocol, model: String) -> Self {
        match protocol {
            WireProtocol::Anthropic => Self::Anthropic(anthropic::AnthropicSseEncoder::new(model)),
            WireProtocol::OpenAiChat => {
                Self::OpenAiChat(openai_chat::OpenAiChatSseEncoder::new(model))
            }
            WireProtocol::OpenAiResponses => {
                Self::OpenAiResponses(openai_responses::OpenAiResponsesSseEncoder::new(model))
            }
            WireProtocol::Gemini => Self::Gemini(gemini::GeminiSseEncoder::new(model)),
        }
    }

    pub fn push_event(&mut self, ev: &CanonicalStreamEvent) -> Vec<String> {
        match self {
            Self::Anthropic(e) => e.push_event(ev),
            Self::OpenAiChat(e) => e.push_event(ev),
            Self::OpenAiResponses(e) => e.push_event(ev),
            Self::Gemini(e) => e.push_event(ev),
        }
    }

    pub fn emit_error(&mut self, message: &str) -> Vec<String> {
        match self {
            Self::Anthropic(e) => e.emit_error(message),
            Self::OpenAiChat(e) => e.emit_error(message),
            Self::OpenAiResponses(e) => e.emit_error(message),
            Self::Gemini(e) => e.emit_error(message),
        }
    }

    #[must_use]
    pub fn format_error_frame(protocol: WireProtocol, message: &str) -> String {
        let mut enc = Self::new(protocol, String::new());
        enc.emit_error(message).concat()
    }

    pub fn finish(&mut self) -> Vec<String> {
        match self {
            Self::Anthropic(e) => e.finish(),
            Self::OpenAiChat(e) => e.finish(),
            Self::OpenAiResponses(e) => e.finish(),
            Self::Gemini(e) => e.finish(),
        }
    }
}
