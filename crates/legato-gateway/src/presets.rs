use serde::{Deserialize, Serialize};

use crate::ir::WireProtocol;

/// Built-in third-party / unofficial provider preset for 1-click onboarding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderPreset {
    pub id: String,
    pub name: String,
    pub protocol: WireProtocol,
    pub base_url: String,
    pub default_models: Vec<String>,
    pub docs_hint: String,
}

#[must_use]
pub fn builtin_presets() -> Vec<ProviderPreset> {
    vec![
        ProviderPreset {
            id: "openrouter".to_owned(),
            name: "OpenRouter".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://openrouter.ai/api/v1".to_owned(),
            default_models: vec![
                "anthropic/claude-sonnet-4.6".to_owned(),
                "openai/gpt-5.4".to_owned(),
                "google/gemini-2.5-pro".to_owned(),
                "deepseek/deepseek-r1".to_owned(),
            ],
            docs_hint: "sk-or-v1-... · 单 Key 调用全厂模型，自动经 Legato 网关跨协议适配"
                .to_owned(),
        },
        ProviderPreset {
            id: "deepseek".to_owned(),
            name: "DeepSeek".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://api.deepseek.com/v1".to_owned(),
            default_models: vec!["deepseek-reasoner".to_owned(), "deepseek-chat".to_owned()],
            docs_hint: "官方 DeepSeek API · 自动适配 Claude Code 与 Codex CLI".to_owned(),
        },
        ProviderPreset {
            id: "anthropic-relay".to_owned(),
            name: "Anthropic 官方 / 中转站".to_owned(),
            protocol: WireProtocol::Anthropic,
            base_url: "https://api.anthropic.com".to_owned(),
            default_models: vec![
                "claude-sonnet-4-6".to_owned(),
                "claude-opus-4-6".to_owned(),
                "claude-haiku-4-5".to_owned(),
            ],
            docs_hint: "Anthropic Messages 协议 · 同协议零损直通，同时跨协议赋能 Codex".to_owned(),
        },
        ProviderPreset {
            id: "openai-relay".to_owned(),
            name: "OpenAI 官方 / Responses 中转".to_owned(),
            protocol: WireProtocol::OpenAiResponses,
            base_url: "https://api.openai.com/v1".to_owned(),
            default_models: vec![
                "gpt-5.4".to_owned(),
                "gpt-5.3-codex".to_owned(),
                "o4-mini".to_owned(),
            ],
            docs_hint: "OpenAI Responses 协议 · Codex 零损直通，同时跨协议赋能 Claude Code"
                .to_owned(),
        },
        ProviderPreset {
            id: "openai-compat".to_owned(),
            name: "通用 OpenAI 中转站 (One-API / New-API)".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://your-relay.example.com/v1".to_owned(),
            default_models: Vec::new(),
            docs_hint: "填写任意第三方 /v1 地址与 API Key，点「测试并拉取模型」自动发现".to_owned(),
        },
        ProviderPreset {
            id: "gemini".to_owned(),
            name: "Google Gemini API".to_owned(),
            protocol: WireProtocol::Gemini,
            base_url: "https://generativelanguage.googleapis.com".to_owned(),
            default_models: vec!["gemini-2.5-pro".to_owned(), "gemini-2.5-flash".to_owned()],
            docs_hint: "Gemini Developer API Key · 支持 Antigravity 与跨协议调用".to_owned(),
        },
        ProviderPreset {
            id: "moonshot".to_owned(),
            name: "Moonshot Kimi".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://api.moonshot.cn/v1".to_owned(),
            default_models: vec!["kimi-k2-0711-preview".to_owned()],
            docs_hint: "月之暗面 Kimi API · 自动经 Legato 网关跨协议适配".to_owned(),
        },
        ProviderPreset {
            id: "zhipu".to_owned(),
            name: "智谱 GLM".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://open.bigmodel.cn/api/paas/v4".to_owned(),
            default_models: vec!["glm-4.5".to_owned(), "glm-4.5-air".to_owned()],
            docs_hint: "智谱开放平台 API".to_owned(),
        },
        ProviderPreset {
            id: "siliconflow".to_owned(),
            name: "硅基流动 SiliconFlow".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://api.siliconflow.cn/v1".to_owned(),
            default_models: vec![
                "deepseek-ai/DeepSeek-R1".to_owned(),
                "Qwen/Qwen3-Coder-480B-A35B-Instruct".to_owned(),
            ],
            docs_hint: "高性价比托管推理服务".to_owned(),
        },
        ProviderPreset {
            id: "kimi-coding".to_owned(),
            name: "Kimi Code (Coding Plan)".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://api.kimi.com/coding/v1".to_owned(),
            default_models: vec![
                "kimi-for-coding".to_owned(),
                "kimi-k3.1-pro".to_owned(),
                "kimi-k3.1-pro-highspeed".to_owned(),
            ],
            docs_hint: "Kimi Code 官方编程套餐 API · 一份套餐跨 Claude / Codex / Kimi CLI 通用"
                .to_owned(),
        },
        ProviderPreset {
            id: "glm-coding".to_owned(),
            name: "智谱 GLM Coding Plan".to_owned(),
            protocol: WireProtocol::Anthropic,
            base_url: "https://open.bigmodel.cn/api/anthropic".to_owned(),
            default_models: vec![
                "glm-5.4".to_owned(),
                "glm-4.7".to_owned(),
                "glm-4.5".to_owned(),
            ],
            docs_hint:
                "智谱官方编程套餐 · Anthropic 协议直通 Claude Code 并跨协议赋能 Codex / Kimi"
                    .to_owned(),
        },
        ProviderPreset {
            id: "ark-coding".to_owned(),
            name: "火山方舟 Coding Plan".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://ark.cn-beijing.volces.com/api/coding/v3".to_owned(),
            default_models: vec!["doubao-seed-code".to_owned(), "deepseek-v3".to_owned()],
            docs_hint: "火山方舟官方编程套餐 · 聚合 Doubao / DeepSeek / GLM / Kimi 多模型"
                .to_owned(),
        },
        ProviderPreset {
            id: "minimax-coding".to_owned(),
            name: "MiniMax Coding Plan".to_owned(),
            protocol: WireProtocol::Anthropic,
            base_url: "https://api.minimax.io/anthropic".to_owned(),
            default_models: vec!["MiniMax-M4".to_owned(), "MiniMax-M3".to_owned()],
            docs_hint: "MiniMax M Plan 编程套餐 · 原生支持 Anthropic Prompt Caching 与跨工具复用"
                .to_owned(),
        },
        ProviderPreset {
            id: "ollama".to_owned(),
            name: "Ollama (本地模型)".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "http://127.0.0.1:11434/v1".to_owned(),
            default_models: Vec::new(),
            docs_hint: "本机 Ollama 推理引擎 · 无需 API Key，点击「测试连接」自动拉取本地模型"
                .to_owned(),
        },
        ProviderPreset {
            id: "lmstudio".to_owned(),
            name: "LM Studio (本地模型)".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "http://127.0.0.1:1234/v1".to_owned(),
            default_models: Vec::new(),
            docs_hint: "本机 LM Studio Local Server · 无需 API Key，自动跨协议接入全执行者"
                .to_owned(),
        },
        ProviderPreset {
            id: "volcengine".to_owned(),
            name: "火山方舟 Volcengine Ark".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://ark.cn-beijing.volces.com/api/v3".to_owned(),
            default_models: Vec::new(),
            docs_hint: "火山方舟推理接入点".to_owned(),
        },
    ]
}
