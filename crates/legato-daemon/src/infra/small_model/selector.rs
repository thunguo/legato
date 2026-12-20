use std::collections::{HashMap, HashSet};

use legato_gateway::ProviderView;

use super::config::{self, Candidate, Catalog};

fn tier(model: &str) -> Option<u8> {
    // A provider namespace must not influence the model's tier.
    let name = model.rsplit('/').next()?.to_ascii_lowercase();
    if model.split('/').any(|part| matches!(part, "" | "." | ".."))
        || model.chars().any(|c| c.is_control() || c.is_whitespace())
        || model.starts_with("route:")
        || model.contains(['?', '#'])
    {
        return None;
    }
    if let Some((_, tier)) = config::EXACT_TIERS.iter().find(|(id, _)| *id == name) {
        return Some(*tier);
    }
    let tokens: Vec<_> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if tokens.iter().any(|t| config::NON_TEXT.contains(t))
        || config::NON_TEXT_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
    {
        return None;
    }
    Some(
        config::FEATURE_TIERS
            .iter()
            .find(|(phrase, _)| tokens.windows(phrase.len()).any(|window| window == *phrase))
            .map_or(config::UNKNOWN_TIER, |(_, tier)| *tier),
    )
}

pub(super) fn rank(providers: Vec<ProviderView>, previous: &Catalog) -> Catalog {
    let order: HashMap<_, _> = previous
        .candidates
        .iter()
        .enumerate()
        .map(|(index, c)| ((c.provider_id.as_str(), c.model.as_str()), index))
        .collect();
    let mut candidates = Vec::new();
    for provider in providers {
        if !provider.is_configured() {
            continue;
        }
        let mut seen = HashSet::new();
        for model in provider.models.iter().chain(&provider.default_model) {
            if seen.insert(model)
                && let Some(tier) = tier(model)
            {
                candidates.push(Candidate {
                    provider_id: provider.id.clone(),
                    model: model.clone(),
                    tier,
                });
            }
        }
    }
    // Stable sort leaves new ties in the deterministic Gateway list order.
    candidates.sort_by_key(|c| {
        let position = order.get(&(c.provider_id.as_str(), c.model.as_str()));
        (c.tier, position.copied().unwrap_or(usize::MAX))
    });
    Catalog { candidates }
}
