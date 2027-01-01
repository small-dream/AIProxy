use super::*;

mod json_path;
mod managers;
mod map;
mod patterns;
mod rewrite;
mod script;
mod throttle;
mod types;

// Re-export all pub types from types.rs
pub use types::{
    AgentThrottleEndpoint, MapRule, MapTrace, RewriteRule, RewriteRuleMatch, RewriteTrace,
    RewriteTraceEntry, ThrottleProfileData, ThrottleRuleData, ThrottleRuntimeStats, ThrottleTrace,
};

// Re-export all pub structs from managers.rs
pub(crate) use managers::RuntimeRuleSnapshot;
pub use managers::{
    paired_rule_managers, DnsManager, DnsMappingRule, MapManager, RewriteManager, ThrottleManager,
};

// Re-export pub(crate) types that are used outside this module
pub(crate) use types::{
    RequestRuntimeOutcome, RequestScriptOutcome, ThrottleFailure, ThrottleRuntimeSelection,
};

// Re-export pub(crate) functions used outside this module
pub use json_path::{
    json_field_paths_overlap, read_json_field, set_json_path_from_str, validate_json_field_path,
};
pub use patterns::{session_rewrite_url_matches, SESSION_REWRITE_MATCH_TYPE};
pub use preview::{
    evaluate_offline, OfflineEvaluationInput, OfflineEvaluationResult, OfflineHeader,
    OfflineRequestInput, OfflineResponseInput,
};
pub use rewrite::{
    supports_response_body_rewrite, validate_rewrite_rule_actions, RewriteActionType,
};
mod preview;
pub(crate) use map::{
    apply_map_rules, apply_map_rules_with_snapshot, apply_selected_remote_map_rule,
};
pub(crate) use patterns::{compile_match_regex, pattern_matches};
#[cfg(test)]
pub(crate) use rewrite::apply_response_rewrite_rules;
pub(crate) use rewrite::{
    apply_request_rewrite_rules, apply_request_rewrite_rules_with_snapshot,
    apply_response_rewrite_rules_with_snapshot, method_matches, rebuild_request_runtime_state,
    streaming_response_rewrite_kind, strip_plain_body_edit_header_entries,
    strip_plain_body_edit_headers, strip_streaming_body_rewrite_headers, StreamingResponseRewrite,
    StreamingRewriteKind, MAX_SSE_EVENT_BYTES, MAX_SSE_REWRITE_OUTPUT_BYTES,
};
pub(crate) use script::{apply_request_script_rules, apply_response_script_rules};
pub(crate) use throttle::{
    apply_request_throttle, chunk_delay_ms, evaluate_response_throttle, throttle_response_body,
    transfer_delay_ms, THROTTLE_CHUNK_BYTES,
};

// ---------------------------------------------------------------------------
// Pipeline orchestration functions (reference multiple managers)
// ---------------------------------------------------------------------------

/// Look up a DNS override for the given hostname. Returns the target IP if a
/// matching, enabled rule is found (highest priority first).
pub(crate) fn resolve_dns_override(
    dns_manager: &Option<std::sync::Arc<DnsManager>>,
    workspace_id: &str,
    hostname: &str,
) -> Option<std::net::IpAddr> {
    let manager = dns_manager.as_ref()?;
    let mut rules: Vec<_> = manager
        .list_rules()
        .into_iter()
        .filter(|r| {
            r.enabled
                && r.workspace_id == workspace_id
                && pattern_matches(&r.host_pattern, hostname, r.match_type.as_deref())
        })
        .collect();
    // Stable descending sort: on equal priority the rule that appears first
    // wins, matching the rewrite/map rule ordering (max_by_key used to pick
    // the LAST one).
    rules.sort_by_key(|r| std::cmp::Reverse(r.priority));
    // A rule whose target_ip fails to parse is skipped so the next matching
    // rule still applies, instead of discarding the whole override.
    rules.iter().find_map(|rule| {
        rule.target_ip
            .parse()
            .map_err(|error| {
                tracing::warn!(
                    event = "dns_override_invalid_target_ip",
                    rule_id = %rule.id,
                    target_ip = %rule.target_ip,
                    error = %error,
                    "dns_override_invalid_target_ip"
                );
            })
            .ok()
    })
}

pub(crate) fn host_header_value(url: &Url) -> String {
    match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_string(),
    }
}

#[allow(dead_code)]
fn active_rewrite_rules_for_stage(
    rewrite_manager: &Option<Arc<RewriteManager>>,
    workspace_id: &str,
    stage: &str,
    request: &ParsedProxyRequest,
) -> Vec<RewriteRule> {
    let Some(manager) = rewrite_manager else {
        return Vec::new();
    };

    active_rewrite_rules_for_snapshot(&manager.runtime_snapshot(), workspace_id, stage, request)
}

pub(crate) fn active_rewrite_rules_for_snapshot(
    snapshot: &RuntimeRuleSnapshot,
    workspace_id: &str,
    stage: &str,
    request: &ParsedProxyRequest,
) -> Vec<RewriteRule> {
    let now = chrono::Utc::now();
    let mut compiled: Vec<&managers::CompiledRewriteRule> = snapshot
        .rewrite
        .iter()
        .filter(|cr| cr.rule.enabled)
        .filter(|cr| cr.expires_at.is_none_or(|deadline| deadline > now))
        .filter(|cr| cr.rule.workspace_id == workspace_id)
        .filter(|cr| rule_stage_matches(&cr.rule.r#match.stage, stage))
        .filter(|cr| method_matches(&cr.rule.r#match.methods, &request.method))
        .filter(|cr| host_lock_matches(cr.host_lock.as_deref(), &request.host))
        .filter(|cr| {
            // Use pre-compiled regex for "regex" match type; fall back to
            // pattern_matches for other match types (exact/wildcard/contains).
            match cr.rule.r#match.match_type.as_deref() {
                Some("regex") => cr
                    .compiled_match
                    .as_ref()
                    .is_some_and(|re| re.is_match(request.url.as_str())),
                Some(SESSION_REWRITE_MATCH_TYPE) => cr
                    .session_url
                    .as_ref()
                    .is_some_and(|expected| session_rewrite_url_matches(expected, &request.url)),
                _ => pattern_matches(
                    &cr.rule.r#match.url_pattern,
                    request.url.as_str(),
                    cr.rule.r#match.match_type.as_deref(),
                ),
            }
        })
        .collect::<Vec<_>>();

    compiled.sort_by_key(|cr| std::cmp::Reverse(cr.rule.priority));
    compiled.into_iter().map(|cr| cr.rule.clone()).collect()
}

#[allow(dead_code)]
fn active_map_rule_for_request(
    map_manager: &Option<Arc<MapManager>>,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> Option<MapRule> {
    let Some(manager) = map_manager else {
        return None;
    };

    active_map_rule_for_snapshot(&manager.runtime_snapshot(), workspace_id, request)
}

fn active_map_rule_for_snapshot(
    snapshot: &RuntimeRuleSnapshot,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> Option<MapRule> {
    let mut rules: Vec<MapRule> = snapshot
        .map
        .iter()
        .filter(|entry| entry.rule.enabled)
        .filter(|entry| entry.rule.workspace_id == workspace_id)
        .filter(|entry| host_lock_matches(entry.host_lock.as_deref(), &request.host))
        .filter(|entry| {
            pattern_matches(
                &entry.rule.source_pattern,
                request.url.as_str(),
                entry.rule.match_type.as_deref(),
            )
        })
        .map(|entry| entry.rule.clone())
        .collect();

    rules.sort_by_key(|r| std::cmp::Reverse(r.priority));
    rules.into_iter().next()
}

/// Preview of the winning Map rule for the request-body gate. A successful
/// remote mapping yields the candidate request so the gate can evaluate
/// post-map rules without mutating the real request or emitting a trace.
#[derive(Debug)]
pub(crate) enum RequestMapPreview {
    None,
    Local,
    Remote {
        rule: Box<MapRule>,
        request: Box<ParsedProxyRequest>,
    },
    RemoteFailed,
    Unsupported,
}

pub(crate) fn preview_request_map_rule(
    snapshot: &RuntimeRuleSnapshot,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> RequestMapPreview {
    let Some(rule) = active_map_rule_for_snapshot(snapshot, workspace_id, request) else {
        return RequestMapPreview::None;
    };
    match rule.mode.as_str() {
        "local" => RequestMapPreview::Local,
        "remote" => {
            let mut candidate = request.clone();
            match map::preview_remote_map_rule(&mut candidate, &rule) {
                Ok(_) => RequestMapPreview::Remote {
                    rule: Box::new(rule),
                    request: Box::new(candidate),
                },
                Err(_) => RequestMapPreview::RemoteFailed,
            }
        }
        _ => RequestMapPreview::Unsupported,
    }
}

// ---------------------------------------------------------------------------
// Request-body passthrough gate helpers (P1-2)
//
// `request_stream::request_body_mode_for_request` must decide, before the
// request body is consumed, whether the request-stage pipeline could observe
// or mutate the complete body. These helpers mirror the exact matching
// filters used by the real pipeline so the gate can only be more
// conservative, never less.
// ---------------------------------------------------------------------------

/// Whether any enabled request-stage rewrite rule matches `request`.
pub(crate) fn request_rewrite_rules_match(
    snapshot: &RuntimeRuleSnapshot,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> bool {
    !active_rewrite_rules_for_snapshot(snapshot, workspace_id, "request", request).is_empty()
}

/// Whether any enabled request-stage script rule matches `request`.
pub(crate) fn request_script_rules_match(
    script_manager: &Option<Arc<ScriptManager>>,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> bool {
    !active_script_rules_for_stage(script_manager, workspace_id, "request", request).is_empty()
}

/// Whether any enabled response-stage script rule matches `request`.
///
/// Response-stage script hooks receive the captured request body via
/// `build_script_request` and may use it for HMAC/signature/derived-response
/// logic. A streamed request whose body is only a 20 MiB prefix would make such
/// scripts compute the wrong result, so matching response-stage script rules
/// must keep the full-body buffered path too (P1-2).
pub(crate) fn response_script_rules_match(
    script_manager: &Option<Arc<ScriptManager>>,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> bool {
    !active_script_rules_for_stage(script_manager, workspace_id, "response", request).is_empty()
}

/// Resolve the throttle selection the request pipeline would use for
/// `request`: a targeted Agent endpoint rule first, then a workspace throttle
/// rule / active profile. Mirrors the inline logic in
/// [`apply_request_runtime_rules_with_snapshot`] so the streaming gate and the
/// real execution cannot disagree about whether request-stage throttling
/// applies.
pub(crate) fn throttle_selection_for_request(
    throttle_manager: &Option<Arc<ThrottleManager>>,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> Option<ThrottleRuntimeSelection> {
    agent_throttle_selection(throttle_manager, workspace_id, request)
        .or_else(|| active_throttle_selection_for_request(throttle_manager, workspace_id, request))
}

fn host_lock_matches(host_lock: Option<&str>, request_host: &str) -> bool {
    host_lock.is_none_or(|locked| locked.eq_ignore_ascii_case(request_host))
}

fn active_script_rules_for_stage(
    script_manager: &Option<Arc<ScriptManager>>,
    workspace_id: &str,
    stage: &str,
    request: &ParsedProxyRequest,
) -> Vec<CompiledScriptRule> {
    let Some(manager) = script_manager else {
        return Vec::new();
    };

    // M10: iterate the shared snapshot by reference; clone only the surviving
    // rules. Cloning a `CompiledScriptRule` is cheap now (Arc bumps for the
    // large `compiled_code`/`source_map`/`compiled_match`).
    let snapshot = manager.compiled_rules();
    let mut rules: Vec<CompiledScriptRule> = snapshot
        .iter()
        .filter(|rule| rule.rule.enabled)
        .filter(|rule| rule.rule.workspace_id == workspace_id)
        .filter(|rule| rule_stage_matches(&rule.rule.r#match.stage, stage))
        .filter(|rule| method_matches(&rule.rule.r#match.methods, &request.method))
        .filter(|rule| {
            // Use pre-compiled regex for "regex" match type; fall back to
            // pattern_matches for other match types (exact/wildcard/contains).
            match rule.rule.r#match.match_type.as_deref() {
                Some("regex") => rule
                    .compiled_match
                    .as_ref()
                    .is_some_and(|re| re.is_match(request.url.as_str())),
                _ => pattern_matches(
                    &rule.rule.r#match.url_pattern,
                    request.url.as_str(),
                    rule.rule.r#match.match_type.as_deref(),
                ),
            }
        })
        .cloned()
        .collect();

    rules.sort_by_key(|r| std::cmp::Reverse(r.rule.priority));
    rules
}

pub(crate) fn active_throttle_profile_for_workspace(
    throttle_manager: &Option<Arc<ThrottleManager>>,
    workspace_id: &str,
) -> Option<ThrottleProfileData> {
    let Some(manager) = throttle_manager else {
        return None;
    };

    manager
        .list_profiles()
        .into_iter()
        .find(|profile| profile.workspace_id == workspace_id && profile.enabled)
}

/// Shared stage-vocabulary matcher for rewrite, script, and throttle rules.
/// A blank stage or the aliases "both"/"either" applies to both stages;
/// anything else must equal the current stage (case-insensitive). Accepting
/// both aliases keeps imported rule sets from silently going inert when they
/// were authored with the other rule kind's vocabulary.
pub(crate) fn rule_stage_matches(rule_stage: &str, current_stage: &str) -> bool {
    let normalized = rule_stage.trim();
    normalized.is_empty()
        || normalized.eq_ignore_ascii_case("both")
        || normalized.eq_ignore_ascii_case("either")
        || normalized.eq_ignore_ascii_case(current_stage)
}

pub(crate) fn throttle_selection_matches_stage(
    selection: &ThrottleRuntimeSelection,
    stage: &str,
) -> bool {
    selection
        .rule
        .as_ref()
        .map(|rule| rule_stage_matches(&rule.stage, stage))
        .unwrap_or(true)
}

pub(crate) fn active_throttle_selection_for_request(
    throttle_manager: &Option<Arc<ThrottleManager>>,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> Option<ThrottleRuntimeSelection> {
    let manager = throttle_manager.as_ref()?;
    let profiles = manager.list_profiles();
    let mut rules: Vec<ThrottleRuleData> = manager
        .list_rules()
        .into_iter()
        .filter(|rule| rule.enabled)
        .filter(|rule| rule.workspace_id == workspace_id)
        .filter(|rule| {
            rule_stage_matches(&rule.stage, "request")
                || rule_stage_matches(&rule.stage, "response")
        })
        .filter(|rule| method_matches(&rule.methods, &request.method))
        // R6-4: match against the URL only — NOT `|| request.host`. The OR was
        // inconsistent with rewrite/script/map rules (which all match URL only)
        // and, because `request.url` is an absolute URL that always contains
        // the host, the host fallback was also redundant for the default
        // "contains" match type. Dropping it aligns throttle URL matching with
        // the other rule kinds.
        .filter(|rule| {
            pattern_matches(
                &rule.url_pattern,
                request.url.as_str(),
                rule.match_type.as_deref(),
            )
        })
        .collect();

    rules.sort_by_key(|r| std::cmp::Reverse(r.priority));

    for rule in rules {
        // R6-6: a targeted rule only takes effect when BOTH the rule itself is
        // enabled AND the profile it references is enabled. Without the
        // `profile.enabled` check here, "Disable Throttling" (which clears the
        // active profile by setting every profile `enabled = false`) would
        // leave targeted rules still matching and throttling via their now-
        // disabled profile — while the UI status chip read "off". This mirrors
        // the `profile.enabled` gate already used by the active-profile
        // fallback below (`active_throttle_profile_for_workspace`).
        if let Some(profile) = profiles
            .iter()
            .find(|profile| {
                profile.workspace_id == workspace_id
                    && profile.id == rule.profile_id
                    && profile.enabled
            })
            .cloned()
        {
            return Some(ThrottleRuntimeSelection {
                profile,
                rule: Some(rule),
            });
        }
    }

    active_throttle_profile_for_workspace(throttle_manager, workspace_id).map(|profile| {
        ThrottleRuntimeSelection {
            profile,
            rule: None,
        }
    })
}

fn agent_throttle_selection(
    throttle_manager: &Option<Arc<ThrottleManager>>,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> Option<ThrottleRuntimeSelection> {
    throttle_manager
        .as_ref()?
        .find_agent_endpoint(workspace_id, &request.url, request.method.as_str())
        .map(AgentThrottleEndpoint::into_selection)
}

#[allow(dead_code)]
pub(crate) fn apply_request_runtime_rules(
    rewrite_manager: &Option<Arc<RewriteManager>>,
    map_manager: &Option<Arc<MapManager>>,
    throttle_manager: &Option<Arc<ThrottleManager>>,
    workspace_id: &str,
    request: &mut ParsedProxyRequest,
    is_http2: bool,
) -> Result<RequestRuntimeOutcome, String> {
    let rewrite_traces =
        apply_request_rewrite_rules(rewrite_manager, workspace_id, request, is_http2)?;
    let (local_response, map_traces) = apply_map_rules(map_manager, workspace_id, request)?;
    let throttle_selection =
        throttle_selection_for_request(throttle_manager, workspace_id, request);

    Ok(RequestRuntimeOutcome {
        local_response,
        map_traces,
        rewrite_traces,
        throttle_selection,
    })
}

pub(crate) fn capture_rule_snapshot(
    rewrite_manager: &Option<Arc<RewriteManager>>,
    map_manager: &Option<Arc<MapManager>>,
) -> Arc<RuntimeRuleSnapshot> {
    if let (Some(rewrite), Some(map)) = (rewrite_manager, map_manager)
        && rewrite.shares_runtime_with(map)
    {
        return rewrite.runtime_snapshot();
    }
    let rewrite = rewrite_manager
        .as_ref()
        .map(|manager| manager.runtime_snapshot())
        .unwrap_or_else(|| {
            Arc::new(RuntimeRuleSnapshot {
                generation: 0,
                rewrite: Arc::new(Vec::new()),
                map: Arc::new(Vec::new()),
            })
        });
    let map = map_manager
        .as_ref()
        .map(|manager| manager.runtime_snapshot())
        .unwrap_or_else(|| {
            Arc::new(RuntimeRuleSnapshot {
                generation: 0,
                rewrite: Arc::new(Vec::new()),
                map: Arc::new(Vec::new()),
            })
        });
    Arc::new(RuntimeRuleSnapshot {
        generation: rewrite.generation.min(map.generation),
        rewrite: Arc::clone(&rewrite.rewrite),
        map: Arc::clone(&map.map),
    })
}

pub(crate) fn apply_request_runtime_rules_with_snapshot(
    snapshot: &RuntimeRuleSnapshot,
    throttle_manager: &Option<Arc<ThrottleManager>>,
    workspace_id: &str,
    request: &mut ParsedProxyRequest,
    is_http2: bool,
) -> Result<RequestRuntimeOutcome, String> {
    let rewrite_traces = rewrite::apply_request_rewrite_rules_with_snapshot(
        snapshot,
        workspace_id,
        request,
        is_http2,
    )?;
    let (local_response, map_traces) =
        map::apply_map_rules_with_snapshot(snapshot, workspace_id, request)?;
    let throttle_selection =
        throttle_selection_for_request(throttle_manager, workspace_id, request);
    Ok(RequestRuntimeOutcome {
        local_response,
        map_traces,
        rewrite_traces,
        throttle_selection,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shared stage vocabulary: blank, "both", and "either" all apply to both
    // stages; anything else must equal the current stage (case-insensitive).
    #[test]
    fn rule_stage_matches_accepts_blank_and_both_aliases() {
        for stage in ["", "  ", "both", "BOTH", "either", "Either"] {
            assert!(
                rule_stage_matches(stage, "request"),
                "stage {stage:?} must match the request stage"
            );
            assert!(
                rule_stage_matches(stage, "response"),
                "stage {stage:?} must match the response stage"
            );
        }
        assert!(rule_stage_matches("request", "request"));
        assert!(rule_stage_matches("REQUEST", "request"));
        assert!(rule_stage_matches("response", "response"));
        assert!(!rule_stage_matches("request", "response"));
        assert!(!rule_stage_matches("response", "request"));
    }

    fn dns_rule(id: &str, priority: u32, target_ip: &str) -> DnsMappingRule {
        DnsMappingRule {
            enabled: true,
            host_pattern: "example.com".to_string(),
            id: id.to_string(),
            match_type: None,
            name: id.to_string(),
            note: None,
            priority,
            target_ip: target_ip.to_string(),
            workspace_id: "default".to_string(),
        }
    }

    fn resolve(manager: DnsManager, hostname: &str) -> Option<std::net::IpAddr> {
        resolve_dns_override(&Some(std::sync::Arc::new(manager)), "default", hostname)
    }

    // Regression: a matching rule whose target_ip fails to parse must be
    // skipped so the next matching rule still applies (previously the whole
    // override returned None).
    #[test]
    fn dns_override_skips_unparsable_target_ip() {
        let manager = DnsManager::new();
        manager.set_rules(vec![
            dns_rule("bad", 10, "not-an-ip"),
            dns_rule("good", 5, "192.168.0.1"),
        ]);

        assert_eq!(
            resolve(manager, "example.com"),
            Some(std::net::IpAddr::from([192, 168, 0, 1]))
        );
    }

    // Regression: equal priorities resolve to the rule that appears first,
    // matching the stable descending sort used by rewrite/map rules
    // (max_by_key used to pick the last one).
    #[test]
    fn dns_override_equal_priority_prefers_first_rule() {
        let manager = DnsManager::new();
        manager.set_rules(vec![
            dns_rule("first", 10, "10.0.0.1"),
            dns_rule("second", 10, "10.0.0.2"),
        ]);

        assert_eq!(
            resolve(manager, "example.com"),
            Some(std::net::IpAddr::from([10, 0, 0, 1]))
        );
    }

    #[test]
    fn dns_override_returns_none_without_a_usable_rule() {
        let manager = DnsManager::new();
        manager.set_rules(vec![dns_rule("bad", 10, "not-an-ip")]);
        // Every matching rule has an unparsable target.
        assert_eq!(resolve(manager, "example.com"), None);

        let manager = DnsManager::new();
        manager.set_rules(vec![dns_rule("good", 10, "10.0.0.1")]);
        // Hostname does not match the rule pattern.
        assert_eq!(resolve(manager, "other.test"), None);

        // No manager at all.
        assert_eq!(resolve_dns_override(&None, "default", "example.com"), None);
    }
}
