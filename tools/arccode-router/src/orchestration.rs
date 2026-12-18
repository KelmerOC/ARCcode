//! Read-only helpers that derive combo / orchestrator views, quota metadata, shared-key
//! conflicts and key-deletion impact from the persisted `RouterState`.

use crate::state::{
    ComboConfig, KeyRecord, KeyStatus, LOCAL_OLLAMA_KEY_ID, ModelTarget, OrchestratorConfig,
    RouterState,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const DEFAULT_CONTEXT: u64 = 128_000;
pub const DEFAULT_OUTPUT: u64 = 16_384;

/// A key can currently serve requests (enabled, not rejected, not cooling down).
pub fn key_is_usable(rec: &KeyRecord, now_ms: i64) -> bool {
    rec.enabled
        && rec.status != KeyStatus::InvalidKey
        && !(rec.status == KeyStatus::Cooldown && rec.cooldown_until_ms.unwrap_or(0) > now_ms)
}

pub fn cooldown_remaining_secs(rec: &KeyRecord, now_ms: i64) -> i64 {
    if rec.status == KeyStatus::Cooldown {
        let until = rec.cooldown_until_ms.unwrap_or(0);
        if until > now_ms {
            return (until - now_ms + 999) / 1000;
        }
    }
    0
}

/// Key records a target can be served by. Explicit `key_id` -> that key only.
pub fn resolve_key_records<'a>(state: &'a RouterState, target: &ModelTarget) -> Vec<&'a KeyRecord> {
    let Some(prov) = state.providers.get(&target.provider) else {
        return Vec::new();
    };
    match &target.key_id {
        Some(kid) => prov.keys.iter().filter(|k| &k.key_id == kid).collect(),
        None => prov.keys.iter().filter(|k| k.enabled).collect(),
    }
}

pub struct TargetStatus {
    pub missing: bool,
    /// (key_id, usable) pairs this target can be served by.
    pub apis: Vec<(String, bool)>,
}

pub fn target_status(state: &RouterState, target: &ModelTarget, now_ms: i64) -> TargetStatus {
    let recs = resolve_key_records(state, target);
    TargetStatus {
        missing: recs.is_empty(),
        apis: recs
            .iter()
            .map(|k| (k.key_id.clone(), key_is_usable(k, now_ms)))
            .collect(),
    }
}

#[derive(Debug, Default)]
pub struct ApiSummary {
    pub missing_api: bool,
    pub active_apis: usize,
    pub total_apis: usize,
    pub missing_targets: Vec<String>,
}

pub fn summarize_targets<'a>(
    state: &RouterState,
    targets: impl IntoIterator<Item = &'a ModelTarget>,
    now_ms: i64,
) -> ApiSummary {
    let mut apis: BTreeMap<(String, String), bool> = BTreeMap::new();
    let mut out = ApiSummary::default();
    for t in targets {
        let st = target_status(state, t, now_ms);
        if st.missing {
            out.missing_api = true;
            out.missing_targets.push(match &t.key_id {
                Some(k) => format!("{}/{} (api {k})", t.provider, t.model),
                None => t.canonical(),
            });
        }
        for (kid, usable) in st.apis {
            apis.insert((t.provider.clone(), kid), usable);
        }
    }
    out.total_apis = apis.len();
    out.active_apis = apis.values().filter(|u| **u).count();
    out
}

fn merge_summary(mut base: Value, s: &ApiSummary) -> Value {
    if let Some(obj) = base.as_object_mut() {
        obj.insert("missing_api".into(), json!(s.missing_api));
        obj.insert("active_apis".into(), json!(s.active_apis));
        obj.insert("total_apis".into(), json!(s.total_apis));
        obj.insert("missing_targets".into(), json!(s.missing_targets));
    }
    base
}

pub fn combo_view(state: &RouterState, combo: &ComboConfig, now_ms: i64) -> Value {
    let summary = summarize_targets(state, combo.models.iter(), now_ms);
    merge_summary(serde_json::to_value(combo).unwrap_or(Value::Null), &summary)
}

/// Resolve the key records two target pools can collide on. Provider-level targets only count
/// when the provider has exactly one enabled key (otherwise the router can spread them).
fn pool_key_set(state: &RouterState, targets: &[ModelTarget]) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    for t in targets {
        match &t.key_id {
            Some(k) => {
                out.insert((t.provider.clone(), k.clone()));
            }
            None => {
                let recs = resolve_key_records(state, t);
                if recs.len() == 1 {
                    out.insert((t.provider.clone(), recs[0].key_id.clone()));
                } else if recs.is_empty() && t.provider == "ollama" {
                    out.insert((t.provider.clone(), LOCAL_OLLAMA_KEY_ID.to_owned()));
                }
            }
        }
    }
    out
}

pub fn shared_key_conflicts(
    state: &RouterState,
    orchestrators: &[ModelTarget],
    workers: &[ModelTarget],
) -> Vec<Value> {
    let a = pool_key_set(state, orchestrators);
    let b = pool_key_set(state, workers);
    a.intersection(&b)
        .map(|(provider, key_id)| {
            let label = state
                .providers
                .get(provider)
                .and_then(|p| p.keys.iter().find(|k| &k.key_id == key_id))
                .map(|k| k.label.clone());
            json!({ "provider": provider, "key_id": key_id, "label": label })
        })
        .collect()
}

pub fn orchestrator_view(state: &RouterState, orch: &OrchestratorConfig, now_ms: i64) -> Value {
    let summary = summarize_targets(
        state,
        orch.orchestrators.iter().chain(orch.workers.iter()),
        now_ms,
    );
    let conflicts = shared_key_conflicts(state, &orch.orchestrators, &orch.workers);
    let mut v = merge_summary(serde_json::to_value(orch).unwrap_or(Value::Null), &summary);
    if let Some(obj) = v.as_object_mut() {
        obj.insert("shared_key_conflicts".into(), json!(conflicts));
        obj.insert(
            "sequential_queue".into(),
            json!(!conflicts.is_empty() && orch.allow_shared_key),
        );
        let caps_o = aggregate_caps(state, &orch.orchestrators);
        let caps_w = aggregate_caps(state, &orch.workers);
        obj.insert("reasoning_supported".into(), json!(caps_o.reasoning || caps_w.reasoning));
        obj.insert("orchestrator_context".into(), json!(caps_o.context));
        obj.insert("worker_context".into(), json!(caps_w.context));
    }
    v
}

pub struct Caps {
    pub context: u64,
    pub output: u64,
    pub reasoning: bool,
}

/// Aggregate capabilities of a target pool: minimum known context/output, reasoning if ANY
/// underlying model reasons (non-reasoning candidates get the effort params stripped at route time).
pub fn aggregate_caps(state: &RouterState, targets: &[ModelTarget]) -> Caps {
    let mut ctx: Option<u64> = None;
    let mut out: Option<u64> = None;
    let mut reasoning = false;
    for t in targets {
        for rec in resolve_key_records(state, t) {
            for m in rec.models.iter().filter(|m| m.id == t.model) {
                if let Some(c) = m.context_limit {
                    ctx = Some(ctx.map_or(c, |cur| cur.min(c)));
                }
                if let Some(o) = m.output_limit {
                    out = Some(out.map_or(o, |cur| cur.min(o)));
                }
                reasoning |= m.reasoning_supported;
            }
        }
    }
    Caps {
        context: ctx.unwrap_or(DEFAULT_CONTEXT),
        output: out.unwrap_or(DEFAULT_OUTPUT),
        reasoning,
    }
}

pub fn reasoning_capability_json(supported: bool) -> Value {
    if supported {
        json!({ "supported": true, "effort": ["low", "medium", "high"] })
    } else {
        json!({ "supported": false })
    }
}

fn target_uses_key(state: &RouterState, t: &ModelTarget, provider: &str, key_id: &str) -> bool {
    if t.provider != provider {
        return false;
    }
    match &t.key_id {
        Some(k) => k == key_id,
        None => {
            // Provider-level target depends on this key only if it is the sole enabled key.
            let recs = resolve_key_records(state, t);
            recs.len() == 1 && recs[0].key_id == key_id
        }
    }
}

/// Impact of deleting a key: combos/orchestrators that will report `missing_api`.
pub fn key_impact(state: &RouterState, provider: &str, key_id: &str) -> Value {
    let affected_combos: Vec<Value> = state
        .combos
        .iter()
        .filter(|c| c.models.iter().any(|t| target_uses_key(state, t, provider, key_id)))
        .map(|c| json!({ "id": c.id, "name": c.name }))
        .collect();
    let affected_orchestrators: Vec<Value> = state
        .orchestrators
        .iter()
        .filter(|o| {
            o.orchestrators
                .iter()
                .chain(o.workers.iter())
                .any(|t| target_uses_key(state, t, provider, key_id))
        })
        .map(|o| json!({ "id": o.id, "name": o.name }))
        .collect();
    let enabled_keys = state
        .providers
        .get(provider)
        .map(|p| p.keys.iter().filter(|k| k.enabled).count())
        .unwrap_or(0);
    let exists = state
        .providers
        .get(provider)
        .is_some_and(|p| p.keys.iter().any(|k| k.key_id == key_id));
    json!({
        "provider": provider,
        "key_id": key_id,
        "exists": exists,
        "last_key_of_provider": exists && enabled_keys <= 1,
        "affected_combos": affected_combos,
        "affected_orchestrators": affected_orchestrators,
    })
}

pub fn orchestrator_status(state: &RouterState, orch: &OrchestratorConfig, now_ms: i64) -> Value {
    let mut cooling: Vec<Value> = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut total = 0usize;
    let mut available = 0usize;
    let mut max_cd = 0i64;
    for t in &orch.workers {
        for rec in resolve_key_records(state, t) {
            if !seen.insert((t.provider.clone(), rec.key_id.clone())) {
                continue;
            }
            total += 1;
            if key_is_usable(rec, now_ms) {
                available += 1;
            }
            let rem = cooldown_remaining_secs(rec, now_ms);
            if rem > 0 {
                max_cd = max_cd.max(rem);
                cooling.push(json!({
                    "provider": t.provider,
                    "key_id": rec.key_id,
                    "label": rec.label,
                    "model": t.model,
                    "cooldown_remaining_secs": rem,
                }));
            }
        }
    }
    let orch_summary = summarize_targets(state, orch.orchestrators.iter(), now_ms);
    let orchestrator_has_quota = orch_summary.active_apis > 0;
    let all_cooling = total > 0 && available == 0;
    json!({
        "id": orch.id,
        "name": orch.name,
        "workers_total": total,
        "workers_available": available,
        "workers_in_cooldown": cooling,
        "max_cooldown_secs": max_cd,
        "all_workers_cooling": all_cooling,
        "orchestrator_has_quota": orchestrator_has_quota,
        "options": if all_cooling {
            json!(["wait", "continue_solo", "switch_model"])
        } else {
            json!([])
        },
        "solo_available": orchestrator_has_quota,
    })
}
