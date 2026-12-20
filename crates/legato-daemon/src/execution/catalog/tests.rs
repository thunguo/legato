use serde_json::json;

use super::*;

#[test]
fn parses_codex_model_pages_and_applies_local_config_override() {
    let page = json!({
        "data": [
            {
                "model": "vibeapi/claude-opus-4-6",
                "displayName": "Claude Opus 4.6 · vibeapi",
                "isDefault": true,
                "defaultReasoningEffort": "ultra",
                "supportedReasoningEfforts": [
                    {"reasoningEffort": "low"},
                    {"reasoningEffort": "medium"},
                    {"reasoningEffort": "high"},
                    {"reasoningEffort": "ultra"},
                    {"reasoningEffort": "persistent"}
                ]
            },
            {
                "model": "grok/grok-4.7",
                "displayName": "Grok 4.7",
                "isDefault": false,
                "supportedReasoningEfforts": [
                    {"reasoningEffort": "high"},
                    {"reasoningEffort": "ultra"}
                ]
            }
        ]
    });
    let mut models = parse_codex_model_pages(&[page]);
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].display_name, "Claude Opus 4.6 · vibeapi");
    assert_eq!(
        models[0].reasoning_efforts,
        vec!["low", "medium", "high", "ultra"]
    );
    assert!(models[0].is_default);

    apply_codex_config_defaults(
        &mut models,
        &json!({"model": "grok/grok-4.7", "model_reasoning_effort": "ultra"}),
    );
    assert!(!models[0].is_default);
    assert!(models[1].is_default);
    assert_eq!(models[1].default_effort.as_deref(), Some("ultra"));
}

#[test]
fn parses_claude_initialize_models_with_effort_levels() {
    let raw = json!([
        {
            "value": "default",
            "displayName": "Default (recommended)",
            "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"]
        },
        {
            "value": "vibeapi/claude-opus-5-5[1m]",
            "displayName": "Claude Opus 5.5 · vibeapi",
            "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"]
        }
    ]);
    let models = parse_claude_initialize_models(&raw);
    assert_eq!(models.len(), 2);
    assert!(models[0].is_default);
    assert_eq!(models[1].id, "vibeapi/claude-opus-5-5[1m]");
    assert_eq!(models[1].display_name, "Claude Opus 5.5 · vibeapi");
    assert_eq!(
        models[1].reasoning_efforts,
        vec!["low", "medium", "high", "xhigh", "max"]
    );
}

#[test]
fn parses_acp_session_models_and_thought_levels() {
    let session = json!({
        "models": {
            "currentModelId": "gemini-3-pro",
            "availableModels": [
                {"modelId": "gemini-3-pro", "name": "Gemini 3 Pro"},
                {"modelId": "gemini-3-flash", "name": "Gemini 3 Flash"}
            ]
        },
        "configOptions": [
            {
                "id": "thought_level",
                "category": "thought_level",
                "currentValue": "high",
                "options": [
                    {"value": "low", "name": "Low"},
                    {"value": "high", "name": "High"}
                ]
            }
        ]
    });
    let models = parse_acp_session_models(&session);
    assert_eq!(models.len(), 2);
    assert!(models[0].is_default);
    assert_eq!(models[0].display_name, "Gemini 3 Pro");
    assert_eq!(models[0].reasoning_efforts, vec!["low", "high"]);
    assert_eq!(models[0].default_effort.as_deref(), Some("high"));
    assert!(!models[1].is_default);
}
