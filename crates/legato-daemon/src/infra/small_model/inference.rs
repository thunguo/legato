use legato_gateway::GatewayRuntime;
use legato_gateway::ir::{
    CanonicalContentPart, CanonicalMessage, CanonicalRequest, CanonicalRole, CanonicalStopReason,
    CanonicalSystemBlock,
};
use legato_gateway::server::CompletionError;

use super::config::{Candidate, MAX_RESPONSE_BYTES};

pub(super) async fn complete(
    gateway: &GatewayRuntime,
    candidate: &Candidate,
    instruction: &str,
    input: &str,
) -> Result<String, CompletionError> {
    let request = CanonicalRequest {
        model: candidate.model.clone(),
        system: vec![CanonicalSystemBlock {
            text: instruction.to_owned(),
            cache_control: None,
        }],
        messages: vec![CanonicalMessage {
            role: CanonicalRole::User,
            parts: vec![CanonicalContentPart::Text(input.to_owned())],
        }],
        tools: Vec::new(),
        tool_choice: None,
        max_tokens: None,
        temperature: None,
        top_p: None,
        stop_sequences: Vec::new(),
        stream: false,
        reasoning_effort: None,
    };
    let reply = gateway
        .complete_once(&candidate.provider_id, &request, MAX_RESPONSE_BYTES)
        .await?;
    if !matches!(
        reply.stop_reason,
        CanonicalStopReason::EndTurn | CanonicalStopReason::StopSequence
    ) {
        return Err(CompletionError::InvalidResponse);
    }
    let mut text = String::new();
    for part in reply.parts {
        match part {
            CanonicalContentPart::Text(value) => text.push_str(&value),
            CanonicalContentPart::Thinking { .. }
            | CanonicalContentPart::RedactedThinking { .. } => {}
            _ => return Err(CompletionError::InvalidResponse),
        }
    }
    if text.trim().is_empty() {
        return Err(CompletionError::InvalidResponse);
    }
    Ok(text)
}
