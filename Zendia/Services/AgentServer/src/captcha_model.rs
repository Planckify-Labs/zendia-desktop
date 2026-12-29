/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Centralized CAPTCHA subagent agent/model configuration, capability inspection, and smart fallback.
//!
//! Supported coding agent CLIs (`claude`, `codex`, `antigravity`, `cursor`, `opencode`, `kiro`) expose very
//! different model catalogs and vision capabilities, and any subset of them may be installed on a given machine.
//! This module resolves the best installed `(agent_id, model, effort, context)` for a CAPTCHA side turn while
//! preserving the main conversation's session whenever a different agent or model is selected.

use crate::detect::{DetectedAgent, normalize_agent_id, spec_by_id};
use crate::harness::{DiscoveredModel, guess_inputs};
use std::collections::BTreeMap;

/// Cross-agent priority order when selecting an installed vision-capable agent automatically.
pub const AUTO_VISION_AGENT_ORDER: &[&str] = &["claude", "antigravity", "codex", "cursor", "kiro", "opencode"];

/// Per-driver heuristics for picking a fast, vision-capable model when the user leaves the subagent model on Auto.
#[derive(Clone, Copy, Debug)]
pub struct DriverSubagentProfile {
    pub agent_id: &'static str,
    /// Ordered lowercase substring patterns matched against `model.id` and `model.name`.
    pub preferred_vision_patterns: &'static [&'static str],
    /// Preferred reasoning efforts (fast first) when the model supports effort levels.
    pub preferred_efforts: &'static [&'static str],
    /// Whether the driver's implicit default model (when no catalog is cached yet) typically supports images.
    pub default_sees_images: bool,
}

/// Centralized per-driver subagent capability profiles.
pub const DRIVER_SUBAGENT_PROFILES: &[DriverSubagentProfile] = &[
    DriverSubagentProfile {
        agent_id: "claude",
        preferred_vision_patterns: &["sonnet", "haiku", "opus"],
        preferred_efforts: &["low", "medium"],
        default_sees_images: true,
    },
    DriverSubagentProfile {
        agent_id: "antigravity",
        preferred_vision_patterns: &[
            "gemini-2.5-flash",
            "gemini-3-flash",
            "flash",
            "helium",
            "carbon",
            "gemini-2.5-pro",
            "gemini-3-pro",
            "pro",
            "neon",
        ],
        preferred_efforts: &["low", "medium", "minimal"],
        default_sees_images: true,
    },
    DriverSubagentProfile {
        agent_id: "codex",
        preferred_vision_patterns: &[
            "gpt-5.4-mini",
            "gpt-5-mini",
            "gpt-5.1-codex-mini",
            "codex-mini",
            "gpt-5.4",
            "gpt-5.3-codex",
            "gpt-5.2-codex",
            "gpt-5.1-codex",
            "gpt-5",
            "gpt-4o-mini",
            "gpt-4o",
            "o4-mini",
        ],
        preferred_efforts: &["low", "medium"],
        default_sees_images: true,
    },
    DriverSubagentProfile {
        agent_id: "cursor",
        preferred_vision_patterns: &["sonnet", "flash", "gpt-5-mini", "gpt-4o", "haiku", "auto"],
        preferred_efforts: &["low", "medium"],
        default_sees_images: true,
    },
    DriverSubagentProfile {
        agent_id: "kiro",
        preferred_vision_patterns: &["sonnet", "haiku", "auto", "opus"],
        preferred_efforts: &["low", "medium"],
        default_sees_images: true,
    },
    DriverSubagentProfile {
        agent_id: "opencode",
        preferred_vision_patterns: &[
            "sonnet",
            "gemini-2.5-flash",
            "flash",
            "gpt-5-mini",
            "gpt-4o",
            "haiku",
            "-vl",
            "vision",
        ],
        preferred_efforts: &["low", "medium"],
        default_sees_images: false,
    },
];

pub fn profile_for(agent_id: &str) -> Option<&'static DriverSubagentProfile> {
    let norm = normalize_agent_id(agent_id);
    DRIVER_SUBAGENT_PROFILES.iter().find(|p| p.agent_id == norm)
}

/// Normalizes a user preference value (`""` / `"auto"` -> `None`).
pub fn normalize_pref(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Returns whether a discovered or named model on `agent_id` supports image input.
pub fn model_supports_image(agent_id: &str, model_id: Option<&str>, catalog: &[DiscoveredModel]) -> bool {
    if let Some(mid) = model_id.filter(|s| !s.is_empty()) {
        if let Some(entry) = catalog.iter().find(|m| m.id == mid) {
            if !entry.input.is_empty() {
                return entry.input.iter().any(|i| i == "image");
            }
            let guessed = guess_inputs(&format!("{} {}", entry.id, entry.name));
            if !guessed.is_empty() {
                return guessed.iter().any(|i| i == "image");
            }
        } else {
            let guessed = guess_inputs(mid);
            if !guessed.is_empty() {
                return guessed.iter().any(|i| i == "image");
            }
        }
    }
    profile_for(agent_id).is_some_and(|p| p.default_sees_images)
}

fn entry_supports_image(agent_id: &str, entry: &DiscoveredModel) -> bool {
    if !entry.input.is_empty() {
        return entry.input.iter().any(|i| i == "image");
    }
    let guessed = guess_inputs(&format!("{} {}", entry.id, entry.name));
    if !guessed.is_empty() {
        return guessed.iter().any(|i| i == "image");
    }
    profile_for(agent_id).is_some_and(|p| p.default_sees_images)
}

fn pick_fast_effort(agent_id: &str, entry: &DiscoveredModel) -> Option<String> {
    if entry.efforts.is_empty() {
        return None;
    }
    if let Some(profile) = profile_for(agent_id) {
        for wanted in profile.preferred_efforts {
            if entry.efforts.iter().any(|e| e == wanted) {
                return Some((*wanted).to_string());
            }
        }
    }
    if entry.effort_in_id {
        entry.default_effort.clone().or_else(|| entry.efforts.first().cloned())
    } else {
        None
    }
}

fn pick_best_from_catalog<'a>(
    agent_id: &str,
    catalog: &'a [DiscoveredModel],
    need_vision: bool,
) -> Option<&'a DiscoveredModel> {
    let eligible: Vec<&DiscoveredModel> = catalog
        .iter()
        .filter(|m| !need_vision || entry_supports_image(agent_id, m))
        .collect();
    if eligible.is_empty() {
        return None;
    }
    if let Some(profile) = profile_for(agent_id) {
        for pat in profile.preferred_vision_patterns {
            if let Some(found) = eligible.iter().copied().find(|m| {
                let hay = format!("{} {}", m.id, m.name).to_ascii_lowercase();
                hay.contains(pat)
            }) {
                return Some(found);
            }
        }
    }
    eligible.first().copied()
}

/// User-level subagent preferences and live runtime context passed into [`resolve_captcha_subagent`].
pub struct SubagentResolveInput<'a> {
    pub configured_agent: &'a str,
    pub configured_model: &'a str,
    pub conv_agent_id: &'a str,
    pub conv_model_id: Option<&'a str>,
    pub has_image: bool,
    pub agents: &'a [DetectedAgent],
    pub models_by_agent: &'a BTreeMap<String, Vec<DiscoveredModel>>,
    pub user_model_by_agent: &'a BTreeMap<String, Option<String>>,
}

/// Concrete resolved execution target for a CAPTCHA subagent side turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSubagentTarget {
    pub agent_id: String,
    pub model: Option<String>,
    pub model_display: Option<String>,
    pub effort: Option<String>,
    pub effort_in_id: bool,
    pub context: Option<String>,
    pub sees_images: bool,
    /// When `false`, the side turn runs with `resume = None` and does not overwrite the conversation's session or model.
    pub same_as_conv_session: bool,
    /// Optional human-readable explanation when a fallback was needed (e.g. configured CLI uninstalled or text-only).
    pub fallback_reason: Option<String>,
}

fn display_agent_name(agent_id: &str, agents: &[DetectedAgent]) -> String {
    agents
        .iter()
        .find(|a| a.id == agent_id)
        .map(|a| a.name.clone())
        .or_else(|| spec_by_id(agent_id).map(|s| s.name.to_string()))
        .unwrap_or_else(|| agent_id.to_string())
}

fn is_installed(agent_id: &str, agents: &[DetectedAgent]) -> bool {
    let norm = normalize_agent_id(agent_id);
    agents.iter().any(|a| a.id == norm && a.installed)
}

fn build_target(
    agent_id: &str,
    entry: Option<&DiscoveredModel>,
    explicit_model: Option<String>,
    sees_images: bool,
    conv_agent_id: &str,
    conv_model_id: Option<&str>,
    fallback_reason: Option<String>,
) -> ResolvedSubagentTarget {
    let model = entry.map(|m| m.id.clone()).or(explicit_model);
    let model_display = entry.map(|m| m.name.clone()).or_else(|| model.clone());
    let effort = entry.and_then(|m| pick_fast_effort(agent_id, m));
    let effort_in_id = entry.is_some_and(|m| m.effort_in_id);
    let same_as_conv_session =
        normalize_agent_id(agent_id) == normalize_agent_id(conv_agent_id) && model.as_deref() == conv_model_id;
    ResolvedSubagentTarget {
        agent_id: normalize_agent_id(agent_id).to_string(),
        model,
        model_display,
        effort,
        effort_in_id,
        context: None,
        sees_images,
        same_as_conv_session,
        fallback_reason,
    }
}

/// Resolves which installed agent CLI + model should run the CAPTCHA subagent side turn.
///
/// Always prefers vision-capable fast models when `has_image` is true, gracefully falls back across installed CLIs
/// when a configured CLI or model is missing/uninstalled/text-only, and returns `None` only if zero CLIs are installed.
pub fn resolve_captcha_subagent(input: &SubagentResolveInput<'_>) -> Option<ResolvedSubagentTarget> {
    let cfg_agent = normalize_pref(input.configured_agent).map(|a| normalize_agent_id(&a).to_string());
    let cfg_model = normalize_pref(input.configured_model);
    let conv_agent = normalize_agent_id(input.conv_agent_id);
    let mut fallback_reason: Option<String> = None;

    let catalog_of =
        |aid: &str| -> &[DiscoveredModel] { input.models_by_agent.get(aid).map(Vec::as_slice).unwrap_or(&[]) };

    // Helper: pick best target for a specific installed agent (optionally honoring an explicit model).
    let try_agent = |aid: &str,
                     wanted_model: Option<&str>,
                     need_vision: bool,
                     reason_in: Option<String>|
     -> Option<ResolvedSubagentTarget> {
        if !is_installed(aid, input.agents) {
            return None;
        }
        let catalog = catalog_of(aid);
        if let Some(mid) = wanted_model {
            if let Some(entry) = catalog.iter().find(|m| m.id == mid) {
                let sees = entry_supports_image(aid, entry);
                if !need_vision || sees {
                    return Some(build_target(
                        aid,
                        Some(entry),
                        None,
                        sees,
                        conv_agent,
                        input.conv_model_id,
                        reason_in,
                    ));
                }
                // Explicit model is text-only while we have an image: try a vision model on the same agent first.
                if let Some(vis) = pick_best_from_catalog(aid, catalog, true) {
                    let why = format!("`{mid}` does not support images; using {} instead", vis.name);
                    return Some(build_target(
                        aid,
                        Some(vis),
                        None,
                        true,
                        conv_agent,
                        input.conv_model_id,
                        Some(why),
                    ));
                }
                return None;
            }
            // Model not found in a populated catalog -> fall back to best model on the same agent.
            if !catalog.is_empty() {
                let best = pick_best_from_catalog(aid, catalog, need_vision)?;
                let sees = entry_supports_image(aid, best);
                let why = format!("`{mid}` is unavailable; using {} instead", best.name);
                return Some(build_target(
                    aid,
                    Some(best),
                    None,
                    sees,
                    conv_agent,
                    input.conv_model_id,
                    Some(why),
                ));
            }
            // Catalog not synced yet: inspect model id heuristically.
            let sees = model_supports_image(aid, Some(mid), catalog);
            if !need_vision || sees {
                return Some(build_target(
                    aid,
                    None,
                    Some(mid.to_string()),
                    sees,
                    conv_agent,
                    input.conv_model_id,
                    reason_in,
                ));
            }
            return None;
        }

        // Auto model on `aid`.
        if !catalog.is_empty() {
            let best = pick_best_from_catalog(aid, catalog, need_vision)?;
            let sees = entry_supports_image(aid, best);
            return Some(build_target(
                aid,
                Some(best),
                None,
                sees,
                conv_agent,
                input.conv_model_id,
                reason_in,
            ));
        }

        // Catalog empty: check user's remembered model on `aid` or the driver's implicit default.
        let user_model = input
            .user_model_by_agent
            .get(aid)
            .and_then(|o| o.as_deref())
            .filter(|s| !s.is_empty());
        let sees = model_supports_image(aid, user_model, catalog);
        if !need_vision || sees {
            return Some(build_target(
                aid,
                None,
                user_model.map(str::to_string),
                sees,
                conv_agent,
                input.conv_model_id,
                reason_in,
            ));
        }
        None
    };

    // 1. User explicitly chose a CAPTCHA subagent CLI.
    if let Some(ref aid) = cfg_agent {
        if is_installed(aid, input.agents) {
            if let Some(target) = try_agent(aid, cfg_model.as_deref(), input.has_image, None) {
                return Some(target);
            }
            let name = display_agent_name(aid, input.agents);
            fallback_reason = Some(format!("{name} has no vision-capable model available"));
        } else {
            let name = display_agent_name(aid, input.agents);
            fallback_reason = Some(format!("{name} is not installed"));
        }
    } else if let Some(ref mid) = cfg_model {
        // 2. Agent is Auto, but user pinned a specific model id: check conversation agent first, then other installed CLIs.
        if is_installed(conv_agent, input.agents) {
            let cat = catalog_of(conv_agent);
            if cat.iter().any(|m| m.id == *mid)
                && let Some(target) = try_agent(conv_agent, Some(mid), input.has_image, None)
            {
                return Some(target);
            }
        }
        for &aid in AUTO_VISION_AGENT_ORDER {
            if aid == conv_agent || !is_installed(aid, input.agents) {
                continue;
            }
            if catalog_of(aid).iter().any(|m| m.id == *mid)
                && let Some(target) = try_agent(aid, Some(mid), input.has_image, None)
            {
                return Some(target);
            }
        }
        // Also try passing through on conv_agent if its catalog is still empty.
        if catalog_of(conv_agent).is_empty()
            && let Some(target) = try_agent(conv_agent, Some(mid), input.has_image, None)
        {
            return Some(target);
        }
        fallback_reason = Some(format!("model `{mid}` is not available on any installed agent"));
    }

    // 3. Auto cascade with vision preference when we have an image:
    //    (a) conversation's own agent first, (b) other installed agents in vision priority order,
    //    (c) any remaining installed agent.
    if input.has_image {
        if let Some(target) = try_agent(conv_agent, None, true, fallback_reason.clone()) {
            return Some(target);
        }
        let cross_reason = fallback_reason.clone().or_else(|| {
            if is_installed(conv_agent, input.agents) {
                let name = display_agent_name(conv_agent, input.agents);
                Some(format!("{name} has no vision model available"))
            } else {
                None
            }
        });
        for &aid in AUTO_VISION_AGENT_ORDER {
            if aid == conv_agent {
                continue;
            }
            if let Some(target) = try_agent(aid, None, true, cross_reason.clone()) {
                return Some(target);
            }
        }
        for agent in input.agents.iter().filter(|a| a.installed) {
            if agent.id == conv_agent || AUTO_VISION_AGENT_ORDER.contains(&agent.id.as_str()) {
                continue;
            }
            if let Some(target) = try_agent(&agent.id, None, true, cross_reason.clone()) {
                return Some(target);
            }
        }
    }

    // 4. Text-only fallback (no screenshot or no installed vision-capable model anywhere): never fail silently.
    let text_reason = fallback_reason.or_else(|| {
        input
            .has_image
            .then(|| "no vision-capable model is installed; observing page text instead".to_string())
    });
    if let Some(target) = try_agent(conv_agent, None, false, text_reason.clone()) {
        return Some(target);
    }
    for &aid in AUTO_VISION_AGENT_ORDER {
        if let Some(target) = try_agent(aid, None, false, text_reason.clone()) {
            return Some(target);
        }
    }
    input
        .agents
        .iter()
        .find(|a| a.installed)
        .and_then(|a| try_agent(&a.id, None, false, text_reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str, name: &str, installed: bool) -> DetectedAgent {
        DetectedAgent {
            id: id.to_string(),
            name: name.to_string(),
            description: String::new(),
            icon: String::new(),
            accent_rgb: (100, 100, 100),
            bin: id.to_string(),
            install: String::new(),
            installed,
            executable: installed.then(|| format!("/usr/bin/{id}")),
            version: installed.then(|| "1.0.0".to_string()),
        }
    }

    fn model(id: &str, name: &str, inputs: &[&str], efforts: &[&str], effort_in_id: bool) -> DiscoveredModel {
        DiscoveredModel {
            id: id.to_string(),
            name: name.to_string(),
            detail: String::new(),
            section: None,
            input: inputs.iter().map(|s| (*s).to_string()).collect(),
            efforts: efforts.iter().map(|s| (*s).to_string()).collect(),
            default_effort: efforts.first().map(|s| (*s).to_string()),
            effort_in_id,
            contexts: Vec::new(),
            context: None,
        }
    }

    #[test]
    fn auto_prefers_fast_vision_model_on_active_agent() {
        let agents = vec![
            agent("claude", "Claude Code", true),
            agent("codex", "Codex", true),
            agent("antigravity", "Antigravity", true),
        ];
        let mut models = BTreeMap::new();
        models.insert(
            "claude".to_string(),
            vec![
                model("opus", "Opus", &["text", "image"], &["low", "medium", "high"], false),
                model(
                    "sonnet",
                    "Sonnet",
                    &["text", "image"],
                    &["low", "medium", "high"],
                    false,
                ),
                model("haiku", "Haiku", &["text", "image"], &["low", "medium"], false),
            ],
        );
        let res = resolve_captcha_subagent(&SubagentResolveInput {
            configured_agent: "",
            configured_model: "",
            conv_agent_id: "claude",
            conv_model_id: Some("opus"),
            has_image: true,
            agents: &agents,
            models_by_agent: &models,
            user_model_by_agent: &BTreeMap::new(),
        })
        .expect("resolved");
        assert_eq!(res.agent_id, "claude");
        assert_eq!(res.model.as_deref(), Some("sonnet"));
        assert_eq!(res.effort.as_deref(), Some("low"));
        assert!(res.sees_images);
        assert!(
            !res.same_as_conv_session,
            "different model must not mutate Opus session"
        );
        assert_eq!(res.fallback_reason, None);
    }

    #[test]
    fn falls_back_cleanly_when_configured_agent_is_not_installed() {
        // User synced config pointing to Claude Code, but this machine only has Codex and Kiro installed.
        let agents = vec![
            agent("claude", "Claude Code", false),
            agent("codex", "Codex", true),
            agent("kiro", "Kiro", true),
        ];
        let mut models = BTreeMap::new();
        models.insert(
            "codex".to_string(),
            vec![
                model(
                    "gpt-5.3-codex",
                    "GPT-5.3 Codex",
                    &["text", "image"],
                    &["low", "high"],
                    false,
                ),
                model(
                    "gpt-5.4-mini",
                    "GPT-5.4 Mini",
                    &["text", "image"],
                    &["low", "medium"],
                    false,
                ),
            ],
        );
        let res = resolve_captcha_subagent(&SubagentResolveInput {
            configured_agent: "claude",
            configured_model: "sonnet",
            conv_agent_id: "codex",
            conv_model_id: Some("gpt-5.3-codex"),
            has_image: true,
            agents: &agents,
            models_by_agent: &models,
            user_model_by_agent: &BTreeMap::new(),
        })
        .expect("resolved");
        assert_eq!(res.agent_id, "codex");
        assert_eq!(res.model.as_deref(), Some("gpt-5.4-mini"));
        assert!(res.sees_images);
        assert!(
            res.fallback_reason
                .as_deref()
                .is_some_and(|r| r.contains("Claude Code is not installed"))
        );
    }

    #[test]
    fn falls_back_across_agents_when_active_agent_has_only_text_models() {
        let agents = vec![
            agent("claude", "Claude Code", false),
            agent("codex", "Codex", false),
            agent("antigravity", "Antigravity", true),
            agent("opencode", "OpenCode", true),
        ];
        let mut models = BTreeMap::new();
        models.insert(
            "opencode".to_string(),
            vec![model("deepseek/deepseek-r1", "DeepSeek R1", &["text"], &[], false)],
        );
        models.insert(
            "antigravity".to_string(),
            vec![
                model(
                    "gemini-2.5-pro",
                    "Gemini 2.5 Pro",
                    &["text", "image"],
                    &["low", "high"],
                    true,
                ),
                model(
                    "gemini-2.5-flash",
                    "Gemini 2.5 Flash",
                    &["text", "image"],
                    &["low", "medium"],
                    true,
                ),
            ],
        );
        let res = resolve_captcha_subagent(&SubagentResolveInput {
            configured_agent: "",
            configured_model: "",
            conv_agent_id: "opencode",
            conv_model_id: Some("deepseek/deepseek-r1"),
            has_image: true,
            agents: &agents,
            models_by_agent: &models,
            user_model_by_agent: &BTreeMap::new(),
        })
        .expect("resolved");
        assert_eq!(res.agent_id, "antigravity");
        assert_eq!(res.model.as_deref(), Some("gemini-2.5-flash"));
        assert_eq!(res.effort.as_deref(), Some("low"));
        assert!(res.effort_in_id);
        assert!(res.sees_images);
        assert!(!res.same_as_conv_session);
    }

    #[test]
    fn falls_back_to_same_agent_vision_model_if_explicit_model_is_text_only() {
        let agents = vec![agent("opencode", "OpenCode", true)];
        let mut models = BTreeMap::new();
        models.insert(
            "opencode".to_string(),
            vec![
                model("deepseek/deepseek-r1", "DeepSeek R1", &["text"], &[], false),
                model(
                    "anthropic/claude-sonnet-4",
                    "Claude Sonnet 4",
                    &["text", "image"],
                    &[],
                    false,
                ),
            ],
        );
        let res = resolve_captcha_subagent(&SubagentResolveInput {
            configured_agent: "opencode",
            configured_model: "deepseek/deepseek-r1",
            conv_agent_id: "opencode",
            conv_model_id: Some("deepseek/deepseek-r1"),
            has_image: true,
            agents: &agents,
            models_by_agent: &models,
            user_model_by_agent: &BTreeMap::new(),
        })
        .expect("resolved");
        assert_eq!(res.agent_id, "opencode");
        assert_eq!(res.model.as_deref(), Some("anthropic/claude-sonnet-4"));
        assert!(res.sees_images);
        assert!(
            res.fallback_reason
                .as_deref()
                .is_some_and(|r| r.contains("does not support images"))
        );
    }

    #[test]
    fn falls_back_to_text_observe_when_no_installed_agent_supports_images() {
        let agents = vec![agent("opencode", "OpenCode", true)];
        let mut models = BTreeMap::new();
        models.insert(
            "opencode".to_string(),
            vec![model("deepseek/deepseek-r1", "DeepSeek R1", &["text"], &[], false)],
        );
        let res = resolve_captcha_subagent(&SubagentResolveInput {
            configured_agent: "",
            configured_model: "",
            conv_agent_id: "opencode",
            conv_model_id: Some("deepseek/deepseek-r1"),
            has_image: true,
            agents: &agents,
            models_by_agent: &models,
            user_model_by_agent: &BTreeMap::new(),
        })
        .expect("resolved");
        assert_eq!(res.agent_id, "opencode");
        assert!(!res.sees_images);
        assert!(res.fallback_reason.is_some());
    }

    #[test]
    fn honors_explicit_configured_kiro_model_when_installed() {
        let agents = vec![agent("claude", "Claude Code", true), agent("kiro", "Kiro", true)];
        let mut models = BTreeMap::new();
        models.insert(
            "kiro".to_string(),
            vec![
                model("claude-haiku-4.5", "Claude Haiku 4.5", &["text", "image"], &[], false),
                model("claude-sonnet-4.5", "Claude Sonnet 4.5", &["text", "image"], &[], false),
            ],
        );
        let res = resolve_captcha_subagent(&SubagentResolveInput {
            configured_agent: "kiro",
            configured_model: "claude-haiku-4.5",
            conv_agent_id: "claude",
            conv_model_id: Some("sonnet"),
            has_image: true,
            agents: &agents,
            models_by_agent: &models,
            user_model_by_agent: &BTreeMap::new(),
        })
        .expect("resolved");
        assert_eq!(res.agent_id, "kiro");
        assert_eq!(res.model.as_deref(), Some("claude-haiku-4.5"));
        assert!(res.sees_images);
        assert!(!res.same_as_conv_session);
        assert_eq!(res.fallback_reason, None);
    }
}
