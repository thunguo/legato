use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Wire API dialect spoken by an inbound agent client or an upstream LLM provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireProtocol {
    Anthropic,
    #[serde(rename = "openai_chat")]
    OpenAiChat,
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
    Gemini,
}

impl WireProtocol {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAiChat => "openai_chat",
            Self::OpenAiResponses => "openai_responses",
            Self::Gemini => "gemini",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanonicalRole {
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanonicalSystemBlock {
    pub text: String,
    pub cache_control: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CanonicalContentPart {
    Text(String),
    ImageUrl {
        url: String,
        detail: Option<String>,
    },
    ImageBase64 {
        media_type: String,
        data: String,
    },
    Thinking {
        text: String,
        signature: Option<String>,
    },
    RedactedThinking {
        data: String,
    },
    ToolCall {
        id: String,
        name: String,
        arguments_json: String,
    },
    ToolResult {
        tool_call_id: String,
        content: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanonicalMessage {
    pub role: CanonicalRole,
    pub parts: Vec<CanonicalContentPart>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanonicalTool {
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CanonicalToolChoice {
    Auto,
    Any,
    None,
    Specific(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanonicalRequest {
    pub model: String,
    pub system: Vec<CanonicalSystemBlock>,
    pub messages: Vec<CanonicalMessage>,
    pub tools: Vec<CanonicalTool>,
    pub tool_choice: Option<CanonicalToolChoice>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub stop_sequences: Vec<String>,
    pub stream: bool,
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CanonicalUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanonicalStopReason {
    #[default]
    EndTurn,
    ToolUse,
    MaxTokens,
    StopSequence,
    ContentFilter,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanonicalResponse {
    pub id: String,
    pub model: String,
    pub parts: Vec<CanonicalContentPart>,
    pub stop_reason: CanonicalStopReason,
    pub usage: CanonicalUsage,
}

/// Lossless streaming event normalized across Anthropic, OpenAI Chat, OpenAI Responses, and Gemini.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CanonicalStreamEvent {
    MessageStart {
        id: String,
        model: String,
        input_tokens: u64,
    },
    TextDelta {
        text: String,
    },
    ThinkingDelta {
        text: String,
    },
    ThinkingSignatureDelta {
        signature: String,
    },
    RedactedThinking {
        data: String,
    },
    ToolCallStart {
        id: String,
        name: String,
    },
    ToolCallArgsDelta {
        id: String,
        arguments_delta: String,
    },
    UsageUpdate(CanonicalUsage),
    MessageDelta {
        stop_reason: CanonicalStopReason,
        usage: Option<CanonicalUsage>,
    },
    Error {
        message: String,
    },
    MessageStop,
}

/// Map a reasoning effort string to an Anthropic thinking token budget.
#[must_use]
pub fn effort_to_thinking_budget(effort: &str, max_tokens: Option<u32>) -> Option<u32> {
    let raw = match effort.to_ascii_lowercase().as_str() {
        "none" | "off" => return None,
        "minimal" => 1024,
        "low" => 2048,
        "medium" => 8192,
        "high" => 16384,
        "xhigh" | "max" => 32768,
        "ultra" => 49152,
        _ => return None,
    };
    let cap = max_tokens.map(|m| m.saturating_sub(1024).max(1024));
    Some(match cap {
        Some(limit) => raw.min(limit),
        None => raw,
    })
}

/// Map an Anthropic thinking budget back to a standard reasoning effort label.
#[must_use]
pub fn thinking_budget_to_effort(budget: u32) -> String {
    if budget <= 2048 {
        "low".to_owned()
    } else if budget <= 10240 {
        "medium".to_owned()
    } else if budget <= 24576 {
        "high".to_owned()
    } else {
        "xhigh".to_owned()
    }
}
