use legato_gateway::{
    AgentGatewayBinding, AutoRouteRule as GwAutoRouteRule, AutoRoutingConfig as GwAutoRoutingConfig,
    ExecutionFailureKind as GwExecutionFailureKind, ExecutionSlot as GwExecutionSlot,
    FailoverPolicyMode as GwFailoverPolicyMode, HealthState as GwHealthState,
    LocalEngineSnapshot as GwLocalEngineSnapshot, SlotCooldownSnapshot as GwSlotCooldownSnapshot,
    WireProtocol as GwWireProtocol, slot_cooldown_key,
};
use legato_protocol::{
    AgentAvailability, AgentBinding, AutoRouteDecision, AutoRouteRule, AutoRoutingConfig,
    ExecutionFailureKind, ExecutionSlot, FailoverPolicyMode, GatewayWireProtocol, IsolationMode,
    LocalEngineInfo, ProviderHealthState, SlotCooldownInfo,
};

use crate::adapter::AgentRegistry;

#[must_use]
pub fn to_gw_binding(b: &AgentBinding) -> AgentGatewayBinding {
    match b {
        AgentBinding::NativeOfficial => AgentGatewayBinding::NativeOfficial,
        AgentBinding::LegatoGateway {
            target_id,
            default_model,
        } => AgentGatewayBinding::LegatoGateway {
            target_id: target_id.clone(),
            default_model: default_model.clone(),
        },
    }
}

#[must_use]
pub fn from_gw_binding(b: &AgentGatewayBinding) -> AgentBinding {
    match b {
        AgentGatewayBinding::NativeOfficial => AgentBinding::NativeOfficial,
        AgentGatewayBinding::LegatoGateway {
            target_id,
            default_model,
        } => AgentBinding::LegatoGateway {
            target_id: target_id.clone(),
            default_model: default_model.clone(),
        },
    }
}

#[must_use]
pub fn to_gw_policy(p: FailoverPolicyMode) -> GwFailoverPolicyMode {
    match p {
        FailoverPolicyMode::SmartTiered => GwFailoverPolicyMode::SmartTiered,
        FailoverPolicyMode::AlwaysAuto => GwFailoverPolicyMode::AlwaysAuto,
        FailoverPolicyMode::ManualOnly => GwFailoverPolicyMode::ManualOnly,
    }
}

#[must_use]
pub fn from_gw_policy(p: GwFailoverPolicyMode) -> FailoverPolicyMode {
    match p {
        GwFailoverPolicyMode::SmartTiered => FailoverPolicyMode::SmartTiered,
        GwFailoverPolicyMode::AlwaysAuto => FailoverPolicyMode::AlwaysAuto,
        GwFailoverPolicyMode::ManualOnly => FailoverPolicyMode::ManualOnly,
    }
}

#[must_use]
pub fn from_gw_failure_kind(k: GwExecutionFailureKind) -> ExecutionFailureKind {
    match k {
        GwExecutionFailureKind::QuotaExhausted => ExecutionFailureKind::QuotaExhausted,
        GwExecutionFailureKind::RateLimited => ExecutionFailureKind::RateLimited,
        GwExecutionFailureKind::AuthRequired => ExecutionFailureKind::AuthRequired,
        GwExecutionFailureKind::Unavailable => ExecutionFailureKind::Unavailable,
        GwExecutionFailureKind::Other => ExecutionFailureKind::Other,
    }
}

#[must_use]
pub fn to_gw_slot(s: &ExecutionSlot) -> GwExecutionSlot {
    GwExecutionSlot {
        id: s.id.clone(),
        label: s.label.clone(),
        agent_id: s.agent_id.clone(),
        binding: to_gw_binding(&s.binding),
        model: s.model.clone(),
        enabled: s.enabled,
    }
}

#[must_use]
pub fn from_gw_slot(s: &GwExecutionSlot) -> ExecutionSlot {
    ExecutionSlot {
        id: s.id.clone(),
        label: s.label.clone(),
        agent_id: s.agent_id.clone(),
        binding: from_gw_binding(&s.binding),
        model: s.model.clone(),
        enabled: s.enabled,
    }
}

#[must_use]
pub fn to_gw_auto_routing(c: &AutoRoutingConfig) -> GwAutoRoutingConfig {
    GwAutoRoutingConfig {
        default_slot: c.default_slot.as_ref().map(to_gw_slot),
        rules: c
            .rules
            .iter()
            .map(|r| GwAutoRouteRule {
                id: r.id.clone(),
                name: r.name.clone(),
                keywords: r.keywords.clone(),
                access_filter: r.access_filter.clone(),
                target: to_gw_slot(&r.target),
                enabled: r.enabled,
            })
            .collect(),
        failover_chain: c.failover_chain.iter().map(to_gw_slot).collect(),
        failover_policy: to_gw_policy(c.failover_policy),
    }
}

#[must_use]
pub fn from_gw_auto_routing(c: &GwAutoRoutingConfig) -> AutoRoutingConfig {
    AutoRoutingConfig {
        default_slot: c.default_slot.as_ref().map(from_gw_slot),
        rules: c
            .rules
            .iter()
            .map(|r| AutoRouteRule {
                id: r.id.clone(),
                name: r.name.clone(),
                keywords: r.keywords.clone(),
                access_filter: r.access_filter.clone(),
                target: from_gw_slot(&r.target),
                enabled: r.enabled,
            })
            .collect(),
        failover_chain: c.failover_chain.iter().map(from_gw_slot).collect(),
        failover_policy: from_gw_policy(c.failover_policy),
    }
}

#[must_use]
pub fn from_gw_cooldown(c: GwSlotCooldownSnapshot) -> SlotCooldownInfo {
    let state = match c.state {
        GwHealthState::Healthy => ProviderHealthState::Healthy,
        GwHealthState::CoolingDown => ProviderHealthState::CoolingDown,
        GwHealthState::CircuitOpen => ProviderHealthState::CircuitOpen,
        GwHealthState::AuthFailed => ProviderHealthState::AuthInvalid,
    };
    SlotCooldownInfo {
        slot_key: c.slot_key,
        state,
        failure_kind: c.failure_kind.map(from_gw_failure_kind),
        cooldown_remaining_secs: c.cooldown_remaining_secs,
        consecutive_failures: c.consecutive_failures,
        last_error: c.last_error,
    }
}

#[must_use]
pub fn from_gw_local_engine(e: GwLocalEngineSnapshot) -> LocalEngineInfo {
    let protocol = match e.protocol {
        GwWireProtocol::Anthropic => GatewayWireProtocol::Anthropic,
        GwWireProtocol::OpenAiChat => GatewayWireProtocol::OpenAiChat,
        GwWireProtocol::OpenAiResponses => GatewayWireProtocol::OpenAiResponses,
        GwWireProtocol::Gemini => GatewayWireProtocol::Gemini,
    };
    LocalEngineInfo {
        preset_id: e.preset_id,
        name: e.name,
        base_url: e.base_url,
        protocol,
        running: e.running,
        latency_ms: e.latency_ms,
        models: e.models,
    }
}

/// Build an `ExecutionSlot` representing the currently active `(agent_id, binding, model)` for a run.
#[must_use]
pub fn current_slot_for_run(
    agents: &AgentRegistry,
    agent_id: &str,
    binding_override: Option<&AgentGatewayBinding>,
    model: Option<&str>,
) -> GwExecutionSlot {
    let binding = binding_override.cloned().unwrap_or_else(|| {
        agents
            .gateway()
            .map(|gw| gw.vault.binding_for_agent(agent_id))
            .unwrap_or(AgentGatewayBinding::NativeOfficial)
    });
    let label = format_slot_label(agents, agent_id, &binding);
    GwExecutionSlot {
        id: slot_cooldown_key(agent_id, &binding),
        label: Some(label),
        agent_id: agent_id.to_owned(),
        binding,
        model: model.map(ToOwned::to_owned),
        enabled: true,
    }
}

/// Human-friendly display label for a slot (`Claude Code · 官方登录` or `Claude Code · Kimi Code`).
#[must_use]
pub fn format_slot_label(
    agents: &AgentRegistry,
    agent_id: &str,
    binding: &AgentGatewayBinding,
) -> String {
    let agent_name = agents
        .info_for(agent_id)
        .map(|a| a.display_name)
        .unwrap_or_else(|| agent_id.to_owned());
    let source_name = match binding {
        AgentGatewayBinding::NativeOfficial => "官方登录".to_owned(),
        AgentGatewayBinding::LegatoGateway { target_id, .. } => {
            if let Some(gw) = agents.gateway() {
                if let Some(gid) = target_id.strip_prefix("route:") {
                    gw.vault
                        .list_routing_groups()
                        .into_iter()
                        .find(|g| g.id == gid)
                        .map(|g| g.name)
                        .unwrap_or_else(|| target_id.clone())
                } else {
                    gw.vault
                        .get_provider(target_id)
                        .map(|(p, _)| p.name)
                        .unwrap_or_else(|| target_id.clone())
                }
            } else {
                target_id.clone()
            }
        }
    };
    format!("{agent_name} · {source_name}")
}

/// Resolve an `"auto"` execution request against persisted Auto-Routing rules, default slot,
/// failover chain, and live slot cooldowns.
#[must_use]
pub fn resolve_auto_route(
    agents: &AgentRegistry,
    prompt: &str,
    isolation_mode: IsolationMode,
) -> AutoRouteDecision {
    let cfg = agents
        .gateway()
        .map(|gw| gw.vault.get_auto_routing())
        .unwrap_or_default();
    let gw = agents.gateway();
    let prompt_lower = prompt.to_ascii_lowercase();
    let is_read_only = isolation_mode == IsolationMode::ReadOnly;

    let mut candidates: Vec<(GwExecutionSlot, String, Option<String>)> = Vec::new();

    // 1. Prompt & access-mode matching rules (first match wins priority).
    for rule in cfg.rules.iter().filter(|r| r.enabled && r.target.enabled) {
        let access_ok = match rule.access_filter.as_deref() {
            Some("read_only") => is_read_only,
            Some("write") => !is_read_only,
            _ => true,
        };
        if !access_ok {
            continue;
        }
        let kw_match = if rule.keywords.is_empty() {
            true
        } else {
            rule.keywords.iter().any(|kw| {
                let k = kw.trim();
                !k.is_empty()
                    && (prompt_lower.contains(&k.to_ascii_lowercase()) || prompt.contains(k))
            })
        };
        if kw_match {
            candidates.push((
                rule.target.clone(),
                format!("命中规则「{}」", rule.name),
                Some(rule.name.clone()),
            ));
        }
    }

    // 2. Default preferred slot.
    if let Some(def) = &cfg.default_slot
        && def.enabled
    {
        candidates.push((def.clone(), "默认首选槽位".to_owned(), None));
    }

    // 3. Enabled failover chain slots.
    for slot in cfg.failover_chain.iter().filter(|s| s.enabled) {
        candidates.push((slot.clone(), "按接力链顺位匹配".to_owned(), None));
    }

    // 4. Live ready agents discovered on this machine (final safety fallback).
    for agent in agents.list() {
        if agent.id == "legato-demo" {
            continue;
        }
        if matches!(
            agent.availability,
            AgentAvailability::Ready | AgentAvailability::Mock
        ) {
            let binding = agent
                .active_binding
                .as_ref()
                .map(to_gw_binding)
                .unwrap_or(AgentGatewayBinding::NativeOfficial);
            candidates.push((
                GwExecutionSlot {
                    id: slot_cooldown_key(&agent.id, &binding),
                    label: Some(format_slot_label(agents, &agent.id, &binding)),
                    agent_id: agent.id.clone(),
                    binding,
                    model: agent.default_model.clone(),
                    enabled: true,
                },
                "本机已就绪执行者".to_owned(),
                None,
            ));
        }
    }

    // Deduplicate candidates by cooldown_key while preserving order.
    let mut seen = std::collections::HashSet::new();
    let mut deduped = Vec::new();
    for item in candidates {
        let key = item.0.cooldown_key();
        if seen.insert(key) {
            deduped.push(item);
        }
    }

    // Pick first ready + non-cooling candidate; record any skipped cooling candidates.
    let mut skipped_cooling = Vec::new();
    let mut chosen: Option<(GwExecutionSlot, String, Option<String>)> = None;
    let mut fallback_cooling: Option<(GwExecutionSlot, String, Option<String>)> = None;

    for (slot, reason, rule_name) in deduped {
        if !agents.is_slot_ready(&slot.agent_id, &slot.binding) {
            continue;
        }
        let key = slot.cooldown_key();
        let cooling = gw
            .as_ref()
            .is_some_and(|g| g.slot_cooldowns.is_cooling_down(&key));
        if cooling {
            skipped_cooling.push(
                slot.label
                    .clone()
                    .unwrap_or_else(|| format_slot_label(agents, &slot.agent_id, &slot.binding)),
            );
            if fallback_cooling.is_none() {
                fallback_cooling = Some((slot, reason, rule_name));
            }
            continue;
        }
        chosen = Some((slot, reason, rule_name));
        break;
    }

    let (mut final_slot, mut final_reason, matched_rule_name) = chosen
        .or(fallback_cooling)
        .unwrap_or_else(|| {
            (
                GwExecutionSlot {
                    id: "legato-demo::native_official".to_owned(),
                    label: Some("Legato Studio Demo".to_owned()),
                    agent_id: "legato-demo".to_owned(),
                    binding: AgentGatewayBinding::NativeOfficial,
                    model: Some("studio-v2-preview".to_owned()),
                    enabled: true,
                },
                "使用内置演示执行者".to_owned(),
                None,
            )
        });

    if final_slot.label.is_none() {
        final_slot.label = Some(format_slot_label(
            agents,
            &final_slot.agent_id,
            &final_slot.binding,
        ));
    }
    if !skipped_cooling.is_empty() && matched_rule_name.is_none() {
        final_reason = format!("首选冷却中，已自动选入可用槽位（{final_reason}）");
    }

    let chosen_key = final_slot.cooldown_key();
    let fallback_chain = cfg
        .failover_chain
        .iter()
        .filter(|s| s.enabled && s.cooldown_key() != chosen_key)
        .map(|s| {
            let mut ps = from_gw_slot(s);
            if ps.label.is_none() {
                ps.label = Some(format_slot_label(agents, &s.agent_id, &s.binding));
            }
            ps
        })
        .collect();

    AutoRouteDecision {
        slot: from_gw_slot(&final_slot),
        reason: final_reason,
        matched_rule_name,
        skipped_cooling_slots: skipped_cooling,
        fallback_chain,
    }
}

/// Find the next ready, non-cooling `ExecutionSlot` in `failover_chain` excluding `tried_keys`.
#[must_use]
pub fn next_failover_candidate(
    agents: &AgentRegistry,
    tried_keys: &[String],
) -> Option<GwExecutionSlot> {
    let gw = agents.gateway()?;
    let cfg = gw.vault.get_auto_routing();
    for slot in cfg.failover_chain.into_iter().filter(|s| s.enabled) {
        let key = slot.cooldown_key();
        if tried_keys.iter().any(|t| t == &key) {
            continue;
        }
        if gw.slot_cooldowns.is_cooling_down(&key) {
            continue;
        }
        if !agents.is_slot_ready(&slot.agent_id, &slot.binding) {
            continue;
        }
        let mut resolved = slot;
        if resolved.label.is_none() {
            resolved.label = Some(format_slot_label(
                agents,
                &resolved.agent_id,
                &resolved.binding,
            ));
        }
        return Some(resolved);
    }
    None
}
