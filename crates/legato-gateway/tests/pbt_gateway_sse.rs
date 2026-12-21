//! Property-based tests (Suite #2):
//! 1. `SseParser` under arbitrary random byte chunking produces 100% identical frames
//!    as single-buffer parsing (including multi-byte UTF-8 and CRLF/LF delimiters).
//! 2. Four-protocol translation (`Anthropic`, `OpenAiChat`, `OpenAiResponses`, `Gemini`)
//!    losslessly preserves `ToolCall` IDs (or names for Gemini) and structured JSON arguments.

use legato_gateway::codecs::{decode_request, decode_response, encode_request, encode_response};
use legato_gateway::ir::{
    CanonicalContentPart, CanonicalMessage, CanonicalRequest, CanonicalResponse, CanonicalRole,
    CanonicalStopReason, CanonicalTool, CanonicalUsage, WireProtocol,
};
use legato_gateway::sse::{SseFrame, SseParser, format_sse};
use proptest::prelude::*;
use serde_json::json;

fn pbt_config() -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(128);
    ProptestConfig {
        cases,
        ..ProptestConfig::default()
    }
}

fn arb_sse_events() -> impl Strategy<Value = Vec<(Option<String>, String)>> {
    prop::collection::vec(
        (
            prop::option::of("[a-z_]{2,14}"),
            "[a-zA-Z0-9\u{4e00}-\u{4e30} _.,:{}\\[\\]\"-]{1,48}",
        ),
        1..12,
    )
}

fn arb_chunk_sizes() -> impl Strategy<Value = Vec<usize>> {
    prop::collection::vec(1usize..17usize, 1..40)
}

fn arb_protocol() -> impl Strategy<Value = WireProtocol> {
    prop_oneof![
        Just(WireProtocol::Anthropic),
        Just(WireProtocol::OpenAiChat),
        Just(WireProtocol::OpenAiResponses),
        Just(WireProtocol::Gemini),
    ]
}

proptest! {
    #![proptest_config(pbt_config())]

    #[test]
    fn sse_parser_arbitrary_chunk_boundaries_match_whole_payload(
        events in arb_sse_events(),
        chunk_sizes in arb_chunk_sizes(),
        use_crlf in any::<bool>(),
    ) {
        let mut wire = String::new();
        for (ev, data) in &events {
            let formatted = format_sse(ev.as_deref(), data);
            if use_crlf {
                wire.push_str(&formatted.replace('\n', "\r\n"));
            } else {
                wire.push_str(&formatted);
            }
        }
        let raw_bytes = wire.as_bytes();

        // Reference: single whole-buffer parse
        let mut whole_parser = SseParser::new();
        let mut expected: Vec<SseFrame> = whole_parser.push(raw_bytes);
        expected.extend(whole_parser.finish());

        // Chunked parse with arbitrary random byte slices (even splitting mid UTF-8 char or mid `\r\n`)
        let mut chunked_parser = SseParser::new();
        let mut observed: Vec<SseFrame> = Vec::new();
        let mut offset = 0usize;
        let mut size_idx = 0usize;
        while offset < raw_bytes.len() {
            let step = chunk_sizes[size_idx % chunk_sizes.len()].max(1);
            let end = (offset + step).min(raw_bytes.len());
            observed.extend(chunked_parser.push(&raw_bytes[offset..end]));
            offset = end;
            size_idx += 1;
        }
        observed.extend(chunked_parser.finish());

        prop_assert_eq!(observed, expected);
    }

    #[test]
    fn four_protocol_codecs_preserve_tool_call_id_name_and_arguments(
        protocol in arb_protocol(),
        call_id in "call_[a-z0-9]{4,12}",
        tool_name in "[a-z][a-z0-9_]{2,14}",
        arg_path in "src/[a-z]{2,8}\\.rs",
        arg_count in 0i64..500i64,
    ) {
        let args_val = json!({ "path": arg_path, "limit": arg_count });
        let args_json = serde_json::to_string(&args_val)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;

        // 1. Response encode -> decode preserves ToolCall across all 4 protocols.
        let resp = CanonicalResponse {
            id: "resp_pbt_1".to_owned(),
            model: "test-model".to_owned(),
            parts: vec![
                CanonicalContentPart::Text("Checking file".to_owned()),
                CanonicalContentPart::ToolCall {
                    id: call_id.clone(),
                    name: tool_name.clone(),
                    arguments_json: args_json.clone(),
                },
            ],
            stop_reason: CanonicalStopReason::ToolUse,
            usage: CanonicalUsage {
                input_tokens: 12,
                output_tokens: 8,
                ..CanonicalUsage::default()
            },
        };
        let wire_resp = encode_response(protocol, &resp);
        let decoded_resp = decode_response(protocol, &wire_resp)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let found_call = decoded_resp.parts.iter().find_map(|p| match p {
            CanonicalContentPart::ToolCall { id, name, arguments_json } => {
                Some((id.clone(), name.clone(), arguments_json.clone()))
            }
            _ => None,
        });
        prop_assert!(found_call.is_some(), "missing ToolCall in {:?} response roundtrip", protocol);
        if let Some((dec_id, dec_name, dec_args)) = found_call {
            prop_assert_eq!(dec_name, tool_name.clone());
            // Anthropic, OpenAI Chat, and OpenAI Responses preserve exact call_id verbatim
            if protocol != WireProtocol::Gemini {
                prop_assert_eq!(dec_id, call_id.clone());
            } else {
                prop_assert!(!dec_id.is_empty());
            }
            let parsed_args: serde_json::Value = serde_json::from_str(&dec_args)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert_eq!(parsed_args, args_val.clone());
        }

        // 2. Request encode -> decode preserves tool definition and assistant ToolCall history.
        let req = CanonicalRequest {
            model: "test-model".to_owned(),
            system: Vec::new(),
            messages: vec![
                CanonicalMessage {
                    role: CanonicalRole::User,
                    parts: vec![CanonicalContentPart::Text("Inspect code".to_owned())],
                },
                CanonicalMessage {
                    role: CanonicalRole::Assistant,
                    parts: vec![CanonicalContentPart::ToolCall {
                        id: call_id.clone(),
                        name: tool_name.clone(),
                        arguments_json: args_json,
                    }],
                },
                CanonicalMessage {
                    role: CanonicalRole::Tool,
                    parts: vec![CanonicalContentPart::ToolResult {
                        tool_call_id: call_id.clone(),
                        content: "ok".to_owned(),
                        is_error: false,
                    }],
                },
            ],
            tools: vec![CanonicalTool {
                name: tool_name.clone(),
                description: Some("Read workspace file".to_owned()),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "limit": { "type": "integer" }
                    }
                }),
            }],
            tool_choice: None,
            max_tokens: Some(1024),
            temperature: None,
            top_p: None,
            stop_sequences: Vec::new(),
            stream: false,
            reasoning_effort: None,
        };
        let wire_req = encode_request(protocol, &req);
        let decoded_req = decode_request(protocol, &wire_req)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert!(
            decoded_req.tools.iter().any(|t| t.name == tool_name),
            "tool definition lost in {:?} request roundtrip",
            protocol
        );
        let req_call = decoded_req.messages.iter().flat_map(|m| &m.parts).find_map(|p| match p {
            CanonicalContentPart::ToolCall { id, name, arguments_json } => {
                Some((id.clone(), name.clone(), arguments_json.clone()))
            }
            _ => None,
        });
        prop_assert!(req_call.is_some(), "assistant ToolCall lost in {:?} request roundtrip", protocol);
        if let Some((dec_id, dec_name, dec_args)) = req_call {
            prop_assert_eq!(dec_name, tool_name);
            if protocol != WireProtocol::Gemini {
                prop_assert_eq!(dec_id, call_id);
            }
            let parsed_args: serde_json::Value = serde_json::from_str(&dec_args)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert_eq!(parsed_args, args_val);
        }
    }
}
