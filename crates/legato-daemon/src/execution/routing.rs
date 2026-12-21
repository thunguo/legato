use legato_gateway::{
    LocalEngineSnapshot as GwLocalEngineSnapshot, WireProtocol as GwWireProtocol,
};
use legato_protocol::{
    AgentAvailability, AgentBinding, AutoRouteDecision, ExecutionSlot, GatewayWireProtocol,
    IsolationMode, LocalEngineInfo,
};

use crate::execution::AgentRegistry;
use crate::infra::orchestration_store::{execution_slot_key, slot_cooldown_key};

#[must_use]
pub fn local_engine_to_protocol(e: GwLocalEngineSnapshot) -> LocalEngineInfo {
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
    binding_override: Option<&AgentBinding>,
    model: Option<&str>,
) -> ExecutionSlot {
    let binding = binding_override.cloned().unwrap_or_else(|| {
        agents
            .orchestration()
            .map(|o| o.binding_for_agent(agent_id))
            .unwrap_or(AgentBinding::NativeOfficial)
    });
    let label = format_slot_label(agents, agent_id, &binding);
    ExecutionSlot {
        id: slot_cooldown_key(agent_id, &binding),
        label: Some(label),
        agent_id: agent_id.to_owned(),
        binding,
        model: model.map(ToOwned::to_owned),
        enabled: true,
        native_permission: None,
        smart_risk_assist: None,
    }
}

/// Human-friendly display label for a slot (`Claude Code · 官方登录` or `Claude Code · Kimi Code`).
#[must_use]
pub fn format_slot_label(agents: &AgentRegistry, agent_id: &str, binding: &AgentBinding) -> String {
    let agent_name = agents
        .info_for(agent_id)
        .map(|a| a.display_name)
        .unwrap_or_else(|| agent_id.to_owned());
    let source_name = match binding {
        AgentBinding::NativeOfficial => "官方登录".to_owned(),
        AgentBinding::LegatoGateway { target_id, .. } => {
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
    let orch = agents.orchestration();
    let cfg = orch
        .as_ref()
        .map(|o| o.get_auto_routing())
        .unwrap_or_default();
    let prompt_lower = prompt.to_ascii_lowercase();
    let is_read_only = isolation_mode == IsolationMode::ReadOnly;

    let mut candidates: Vec<(ExecutionSlot, String, Option<String>)> = Vec::new();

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
            let binding = agent.active_binding.unwrap_or(AgentBinding::NativeOfficial);
            candidates.push((
                ExecutionSlot {
                    id: slot_cooldown_key(&agent.id, &binding),
                    label: Some(format_slot_label(agents, &agent.id, &binding)),
                    agent_id: agent.id.clone(),
                    binding,
                    model: agent.default_model.clone(),
                    enabled: true,
                    native_permission: None,
                    smart_risk_assist: None,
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
        let key = execution_slot_key(&item.0);
        if seen.insert(key) {
            deduped.push(item);
        }
    }

    // Pick first ready + non-cooling candidate; record any skipped cooling candidates.
    let mut skipped_cooling = Vec::new();
    let mut chosen: Option<(ExecutionSlot, String, Option<String>)> = None;
    let mut fallback_cooling: Option<(ExecutionSlot, String, Option<String>)> = None;

    for (slot, reason, rule_name) in deduped {
        if !agents.is_slot_ready(&slot.agent_id, &slot.binding) {
            continue;
        }
        let key = execution_slot_key(&slot);
        let cooling = orch
            .as_ref()
            .is_some_and(|o| o.slot_cooldowns.is_cooling_down(&key));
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

    let (mut final_slot, mut final_reason, matched_rule_name) =
        chosen.or(fallback_cooling).unwrap_or_else(|| {
            (
                ExecutionSlot {
                    id: "legato-demo::native_official".to_owned(),
                    label: Some("Legato Studio Demo".to_owned()),
                    agent_id: "legato-demo".to_owned(),
                    binding: AgentBinding::NativeOfficial,
                    model: Some("studio-v2-preview".to_owned()),
                    enabled: true,
                    native_permission: None,
                    smart_risk_assist: None,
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

    let chosen_key = execution_slot_key(&final_slot);
    let fallback_chain = cfg
        .failover_chain
        .iter()
        .filter(|s| s.enabled && execution_slot_key(s) != chosen_key)
        .map(|s| {
            let mut ps = s.clone();
            if ps.label.is_none() {
                ps.label = Some(format_slot_label(agents, &s.agent_id, &s.binding));
            }
            ps
        })
        .collect();

    AutoRouteDecision {
        slot: final_slot,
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
) -> Option<ExecutionSlot> {
    let orch = agents.orchestration()?;
    let cfg = orch.get_auto_routing();
    for slot in cfg.failover_chain.into_iter().filter(|s| s.enabled) {
        let key = execution_slot_key(&slot);
        if tried_keys.iter().any(|t| t == &key) {
            continue;
        }
        if orch.slot_cooldowns.is_cooling_down(&key) {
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
