use crate::prober::EndpointOverrides;
use crate::providers::{EXCLUDED_PROVIDERS, check_excluded, find_provider};
use crate::redact::{SecretRedactor, mask_key};
use crate::revolver::{MAX_COOLDOWN_SECS, apply_bounded_cooldown};
use crate::server::{
    AppServerState, add_key_core, build_router, ensure_local_token, refresh_provider_core,
    set_combo_core,
};
use crate::state::{AppPaths, ComboRole, KeyStatus, ModelProbeStatus, RouterState, ThinkingLevel};
use crate::vault::{MAX_CREDENTIAL_SECRET_BYTES, MemoryVault, VaultBackend};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::net::TcpListener;
use uuid::Uuid;

fn temp_paths(tag: &str) -> AppPaths {
    let dir = std::env::temp_dir().join(format!("arccode-router-test-{tag}-{}", Uuid::new_v4().simple()));
    AppPaths::from_arcapp_home(dir)
}

fn dir_contains_string(root: &Path, needle: &str) -> bool {
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if dir_contains_string(&p, needle) {
                return true;
            }
        } else if let Ok(text) = fs::read_to_string(&p)
            && text.contains(needle)
        {
            return true;
        }
    }
    false
}

#[cfg(windows)]
#[test]
fn windows_credential_manager_store_read_delete_and_size_limit() {
    use crate::vault::WindowsCredentialVault;

    let vault = WindowsCredentialVault;
    let uid = Uuid::new_v4().simple().to_string();
    let target_a = format!("ARCapp/ArcCode/test/{uid}/key-a");
    let target_b = format!("ARCapp/ArcCode/test/{uid}/key-b");
    let prefix = format!("ARCapp/ArcCode/test/{uid}/");

    let secret_a = "AIzaSyTestSecretKey_Alpha_1234567890";
    let secret_b = "sk-or-v1-TestSecretKey_Beta_9876543210";

    vault.store(&target_a, "google", secret_a).expect("store A");
    vault.store(&target_b, "openrouter", secret_b).expect("store B");

    assert_eq!(vault.read(&target_a).expect("read A").as_deref(), Some(secret_a));
    assert_eq!(vault.read(&target_b).expect("read B").as_deref(), Some(secret_b));

    let targets = vault.list_targets(&prefix).expect("list targets");
    assert_eq!(targets, vec![target_a.clone(), target_b.clone()]);

    let oversize = "x".repeat(MAX_CREDENTIAL_SECRET_BYTES + 1);
    assert!(vault.store(&format!("{prefix}oversize"), "google", &oversize).is_err());

    assert!(vault.delete(&target_a).expect("delete A"));
    assert!(vault.delete(&target_b).expect("delete B"));
    assert_eq!(vault.read(&target_a).expect("read deleted A"), None);
}

#[test]
fn secret_redactor_masks_and_scrubs_secrets() {
    let redactor = SecretRedactor::new();
    let fake_key = "AIzaSyVerySecretTestKey9876543210XYZ";
    redactor.register(fake_key);

    assert_eq!(mask_key(fake_key), "AIza...0XYZ");
    let scrubbed = redactor.redact(&format!(
        "Authorization: Bearer {fake_key} failed at https://api.example?key={fake_key}"
    ));
    assert!(!scrubbed.contains(fake_key));
    assert!(!scrubbed.contains("VerySecret"));
    assert!(scrubbed.contains("[REDACTED]"));
}

#[test]
fn privacy_flags_and_excluded_providers_enforced() {
    let google = find_provider("google").expect("google");
    assert!(google.trains_on_free_prompts);

    let mistral = find_provider("mistral").expect("mistral");
    assert!(mistral.trains_on_free_prompts);
    assert_eq!(mistral.rps_limit, Some(1));

    let openrouter = find_provider("openrouter").expect("openrouter");
    assert!(!openrouter.trains_on_free_prompts);

    for (excluded_id, _) in EXCLUDED_PROVIDERS {
        assert!(check_excluded(excluded_id).is_some());
        assert!(find_provider(excluded_id).is_err());
    }
}

#[tokio::test]
async fn prober_20s_sorts_favorites_and_latency_and_marks_timeouts_at_bottom() {
    let paths = temp_paths("prober");
    let vault = Arc::new(MemoryVault::new());

    let app_mock = Router::new()
        .route(
            "/models",
            get(|| async {
                Json(json!({
                    "data": [
                        { "id": "openrouter/slow-timeout:free", "name": "Slow Timeout" },
                        { "id": "openrouter/medium-ok:free", "name": "Medium OK" },
                        { "id": "openrouter/fast-ok:free", "name": "Fast OK" },
                        { "id": "openrouter/fav-ok:free", "name": "Fav OK" }
                    ]
                }))
            }),
        )
        .route(
            "/chat",
            post(|Json(body): Json<Value>| async move {
                let model = body.get("model").and_then(Value::as_str).unwrap_or("");
                match model {
                    "openrouter/fast-ok:free" => {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        (StatusCode::OK, Json(json!({ "choices": [{ "message": { "content": "ok" } }] })))
                    }
                    "openrouter/medium-ok:free" => {
                        tokio::time::sleep(Duration::from_millis(90)).await;
                        (StatusCode::OK, Json(json!({ "choices": [{ "message": { "content": "ok" } }] })))
                    }
                    "openrouter/fav-ok:free" => {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        (StatusCode::OK, Json(json!({ "choices": [{ "message": { "content": "ok" } }] })))
                    }
                    "openrouter/slow-timeout:free" => {
                        tokio::time::sleep(Duration::from_millis(700)).await;
                        (StatusCode::OK, Json(json!({ "choices": [{ "message": { "content": "late" } }] })))
                    }
                    _ => (StatusCode::NOT_FOUND, Json(json!({ "error": { "message": "not found" } }))),
                }
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = listener.local_addr().unwrap();
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app_mock).await;
    });

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "openrouter".to_owned(),
        EndpointOverrides {
            models_url: Some(format!("http://{mock_addr}/models")),
            chat_url: Some(format!("http://{mock_addr}/chat")),
        },
    );

    let redactor = Arc::new(SecretRedactor::new());
    let local_token = ensure_local_token(&paths, vault.as_ref()).unwrap();
    let mut initial_state = RouterState::default();
    initial_state
        .favorites
        .insert("openrouter/openrouter/fav-ok:free".to_owned());

    let app = AppServerState {
        paths: paths.clone(),
        vault: vault.clone(),
        http_client: Client::new(),
        state: Arc::new(RwLock::new(initial_state)),
        redactor,
        local_token,
        endpoint_overrides: overrides,
        models_dev_url: None,
        probe_timeout: Duration::from_millis(300),
        keepalive_interval: Duration::from_secs(15),
    };

    let secret = "sk-or-v1-mockSecretValue9988776655";
    add_key_core(&app, "openrouter", secret, Some("1ra API".into()), false)
        .await
        .expect("add key");

    // Mark favorite via normalized provider/model id after key exists.
    {
        let mut st = app.state.write().unwrap();
        st.favorites.insert("openrouter/openrouter/fav-ok:free".to_owned());
        let favorites = st.favorites.clone();
        if let Some(p) = st.providers.get_mut("openrouter") {
            for k in &mut p.keys {
                crate::state::sort_models("openrouter", &mut k.models, &favorites);
            }
        }
    }

    let st = app.state.read().unwrap();
    let models = &st.providers["openrouter"].keys[0].models;
    assert_eq!(models.len(), 4);
    assert_eq!(models[0].id, "openrouter/fav-ok:free");
    assert_eq!(models[1].id, "openrouter/fast-ok:free");
    assert_eq!(models[2].id, "openrouter/medium-ok:free");
    assert_eq!(models[3].id, "openrouter/slow-timeout:free");
    assert_eq!(models[3].status, ModelProbeStatus::Timeout);
    assert_eq!(models[3].status_label, "Sin respuesta (>20s)");
    assert!(models[0].status.is_green() && models[1].status.is_green() && models[2].status.is_green());

    assert!(!dir_contains_string(&paths.arcapp_home, secret));

    server_handle.abort();
    let _ = fs::remove_dir_all(&paths.arcapp_home);
}

#[tokio::test]
async fn provider_refresh_eliminates_ghost_models_across_state_and_opencode_json() {
    let paths = temp_paths("refresh");
    let vault = Arc::new(MemoryVault::new());
    let phase = Arc::new(AtomicUsize::new(1));
    let p_clone = phase.clone();

    let app_mock = Router::new()
        .route(
            "/models",
            get(move || {
                let p = p_clone.clone();
                async move {
                    if p.load(Ordering::SeqCst) == 1 {
                        Json(json!({
                            "data": [
                                { "id": "llama-old-ghost" },
                                { "id": "llama-shared" }
                            ]
                        }))
                    } else {
                        Json(json!({
                            "data": [
                                { "id": "llama-shared" },
                                { "id": "qwen-brand-new" }
                            ]
                        }))
                    }
                }
            }),
        )
        .route(
            "/chat",
            post(|| async {
                (
                    StatusCode::OK,
                    Json(json!({ "choices": [{ "message": { "content": "ok" } }] })),
                )
            }),
        )
        .route(
            "/models-dev.json",
            get(|| async {
                Json(json!({
                    "cerebras": {
                        "id": "cerebras",
                        "name": "Cerebras",
                        "models": {
                            "llama-shared": {
                                "id": "llama-shared",
                                "name": "Llama Shared",
                                "limit": { "context": 128000, "output": 8192 },
                                "capabilities": { "tools": { "supported": true }, "reasoning": { "supported": false } }
                            },
                            "qwen-brand-new": {
                                "id": "qwen-brand-new",
                                "name": "Qwen Brand New",
                                "limit": { "context": 65536, "output": 16384 },
                                "capabilities": { "tools": { "supported": true }, "reasoning": { "supported": true } }
                            }
                        }
                    }
                }))
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = listener.local_addr().unwrap();
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app_mock).await;
    });

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "cerebras".to_owned(),
        EndpointOverrides {
            models_url: Some(format!("http://{mock_addr}/models")),
            chat_url: Some(format!("http://{mock_addr}/chat")),
        },
    );

    let redactor = Arc::new(SecretRedactor::new());
    let local_token = ensure_local_token(&paths, vault.as_ref()).unwrap();
    let app = AppServerState {
        paths: paths.clone(),
        vault: vault.clone(),
        http_client: Client::new(),
        state: Arc::new(RwLock::new(RouterState::default())),
        redactor,
        local_token,
        endpoint_overrides: overrides,
        models_dev_url: Some(format!("http://{mock_addr}/models-dev.json")),
        probe_timeout: Duration::from_secs(2),
        keepalive_interval: Duration::from_secs(15),
    };

    // Add 2 keys so refresh must update both keys at once.
    add_key_core(&app, "cerebras", "csk-secret-key-one-1234567890", None, false)
        .await
        .unwrap();
    add_key_core(&app, "cerebras", "csk-secret-key-two-0987654321", None, false)
        .await
        .unwrap();

    // Switch catalog to phase 2 where llama-old-ghost was removed and qwen-brand-new added.
    phase.store(2, Ordering::SeqCst);
    let summary = refresh_provider_core(&app, "cerebras", false).await.unwrap();
    assert_eq!(summary.keys_refreshed, 2);
    assert_eq!(summary.removed_ghost_models, 1);

    let st = app.state.read().unwrap();
    for key in &st.providers["cerebras"].keys {
        let ids: Vec<&str> = key.models.iter().map(|m| m.id.as_str()).collect();
        assert!(!ids.contains(&"llama-old-ghost"));
        assert!(ids.contains(&"llama-shared"));
        assert!(ids.contains(&"qwen-brand-new"));
    }

    let oc_json = fs::read_to_string(&paths.opencode_config_file).unwrap();
    assert!(!oc_json.contains("llama-old-ghost"));
    assert!(oc_json.contains("cerebras/llama-shared"));
    assert!(oc_json.contains("cerebras/qwen-brand-new"));
    assert!(!oc_json.contains("csk-secret-key"));

    server_handle.abort();
    let _ = fs::remove_dir_all(&paths.arcapp_home);
}

#[tokio::test]
async fn revolver_rotates_same_model_keys_catches_200_errors_and_falls_back_to_next_model() {
    let paths = temp_paths("revolver");
    let vault = Arc::new(MemoryVault::new());
    let trace: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mode = Arc::new(AtomicUsize::new(1));
    let cancel_hits = Arc::new(AtomicUsize::new(0));
    let cancel_hit_started = Arc::new(AtomicBool::new(false));

    let trace_clone = trace.clone();
    let mode_clone = mode.clone();
    let ch_clone = cancel_hits.clone();
    let chs_clone = cancel_hit_started.clone();

    let upstream_mock = Router::new()
        .route("/models", get(|| async { Json(json!({ "data": [] })) }))
        .route(
            "/google-chat",
            post(move |headers: axum::http::HeaderMap, Json(body): Json<Value>| {
                let trace = trace_clone.clone();
                let mode = mode_clone.clone();
                let cancel_hits = ch_clone.clone();
                let cancel_started = chs_clone.clone();
                async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_owned();
                    let sess = headers
                        .get("x-session-id")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_owned();
                    let model = body.get("model").and_then(Value::as_str).unwrap_or("").to_owned();
                    let m = mode.load(Ordering::SeqCst);
                    trace.lock().unwrap().push(format!("google:{model}:{auth}:sess={sess}"));

                    if m == 1 {
                        // Key 1 returns HTTP 429 with huge Retry-After; Key 2 succeeds on SAME model.
                        if auth.contains("gkey1") {
                            return (
                                StatusCode::TOO_MANY_REQUESTS,
                                [("retry-after", "999999")],
                                Json(json!({ "error": { "code": 429, "message": "rate limit" } })),
                            )
                                .into_response();
                        }
                        return (
                            StatusCode::OK,
                            Json(json!({
                                "choices": [{ "message": { "content": "answer-from-google-key2" } }],
                                "usage": { "prompt_tokens": 11, "completion_tokens": 7 }
                            })),
                        )
                            .into_response();
                    } else if m == 2 {
                        // Hidden 429 inside HTTP 200 OK on both Google keys -> must fall back to Cerebras!
                        return (
                            StatusCode::OK,
                            Json(json!({
                                "error": { "code": 429, "message": "hidden quota exhaustion inside 200" }
                            })),
                        )
                            .into_response();
                    } else if m == 3 {
                        // Cancel / client abort mode: delay long enough for client to drop connection.
                        cancel_hits.fetch_add(1, Ordering::SeqCst);
                        cancel_started.store(true, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        return (
                            StatusCode::OK,
                            Json(json!({ "choices": [{ "message": { "content": "late" } }] })),
                        )
                            .into_response();
                    } else {
                        // Invalid 401 key test on gkey1, success on gkey2
                        if auth.contains("gkey1") {
                            return (
                                StatusCode::UNAUTHORIZED,
                                Json(json!({ "error": { "code": 401, "message": "bad key" } })),
                            )
                                .into_response();
                        }
                        (
                            StatusCode::OK,
                            Json(json!({ "choices": [{ "message": { "content": "recovered" } }] })),
                        )
                            .into_response()
                    }
                }
            }),
        )
        .route("/cerebras-chat", {
            let trace2 = trace.clone();
            post(move |headers: axum::http::HeaderMap, Json(body): Json<Value>| {
                let trace2 = trace2.clone();
                async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_owned();
                    let model = body.get("model").and_then(Value::as_str).unwrap_or("").to_owned();
                    trace2.lock().unwrap().push(format!("cerebras:{model}:{auth}"));
                    (
                        StatusCode::OK,
                        Json(json!({
                            "choices": [{ "message": { "content": "fallback-from-cerebras" } }],
                            "usage": { "prompt_tokens": 5, "completion_tokens": 4 }
                        })),
                    )
                }
            })
        });

    use axum::response::IntoResponse;

    let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up_listener.local_addr().unwrap();
    let up_handle = tokio::spawn(async move {
        let _ = axum::serve(up_listener, upstream_mock).await;
    });

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "google".to_owned(),
        EndpointOverrides {
            models_url: Some(format!("http://{up_addr}/models")),
            chat_url: Some(format!("http://{up_addr}/google-chat")),
        },
    );
    overrides.insert(
        "cerebras".to_owned(),
        EndpointOverrides {
            models_url: Some(format!("http://{up_addr}/models")),
            chat_url: Some(format!("http://{up_addr}/cerebras-chat")),
        },
    );

    let local_token = ensure_local_token(&paths, vault.as_ref()).unwrap();
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register(&local_token);

    let app = Arc::new(AppServerState {
        paths: paths.clone(),
        vault: vault.clone(),
        http_client: Client::new(),
        state: Arc::new(RwLock::new(RouterState::default())),
        redactor,
        local_token: local_token.clone(),
        endpoint_overrides: overrides,
        models_dev_url: None,
        probe_timeout: Duration::from_secs(2),
        keepalive_interval: Duration::from_secs(15),
    });

    add_key_core(&app, "google", "gkey1-secret-111111", Some("1ra API".into()), true)
        .await
        .unwrap();
    add_key_core(&app, "google", "gkey2-secret-222222", Some("2da API".into()), true)
        .await
        .unwrap();
    add_key_core(&app, "cerebras", "ckey1-secret-333333", Some("1ra API".into()), true)
        .await
        .unwrap();
    set_combo_core(
        &app,
        Some("orq-test".into()),
        "Orq Test",
        ComboRole::Orchestrator,
        &[
            "google/gemini-2.5-pro".into(),
            "cerebras/llama-3.3-70b".into(),
        ],
        ThinkingLevel::Medium,
    )
    .unwrap();

    // Inject cataloged models without running live probe so rotation tests start cleanly with both keys active.
    {
        let mut st = app.state.write().unwrap();
        let now = chrono::Utc::now();
        for prov in ["google", "cerebras"] {
            if let Some(p) = st.providers.get_mut(prov) {
                for k in &mut p.keys {
                    k.status = KeyStatus::Active;
                    k.cooldown_until_ms = None;
                    k.models = vec![crate::state::ProbedModel {
                        id: if prov == "google" {
                            "gemini-2.5-pro".into()
                        } else {
                            "llama-3.3-70b".into()
                        },
                        name: "Test".into(),
                        status: ModelProbeStatus::Ok,
                        status_label: "0.1s".into(),
                        latency_ms: Some(10),
                        context_limit: Some(128000),
                        output_limit: Some(8192),
                        tools_supported: true,
                        reasoning_supported: false,
                        checked_at: now,
                    }];
                }
            }
        }
    }

    let router_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let router_addr = router_listener.local_addr().unwrap();
    let router_handle = tokio::spawn(async move {
        let _ = axum::serve(router_listener, build_router(app.clone())).await;
    });

    let client = Client::new();

    // Scenario 1: Key 1 hits 429 -> rotates to Key 2 on SAME model (gemini-2.5-pro), bounded cooldown <= 900s.
    let res1 = client
        .post(format!("http://{router_addr}/v1/chat/completions"))
        .bearer_auth(&local_token)
        .header("x-arccode-session", "stable-sess-01")
        .json(&json!({
            "model": "combo/orq-test",
            "messages": [{ "role": "user", "content": "hola" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res1.status(), StatusCode::OK);
    assert_eq!(res1.headers().get("x-arccode-provider").unwrap(), "google");
    assert_eq!(res1.headers().get("x-arccode-model").unwrap(), "gemini-2.5-pro");
    assert_eq!(res1.headers().get("x-arccode-rotated-count").unwrap(), "1");
    let body1: Value = res1.json().await.unwrap();
    assert_eq!(
        body1.pointer("/choices/0/message/content").and_then(Value::as_str),
        Some("answer-from-google-key2")
    );

    // Check bounded cooldown helper strictly caps huge retry-after to MAX_COOLDOWN_SECS (900).
    let (_, bounded_until) = apply_bounded_cooldown(0, Some(999_999), 1_000_000);
    assert_eq!(bounded_until, 1_000_000 + MAX_COOLDOWN_SECS * 1000);

    // Scenario 2: Mode 2 returns hidden 429 inside HTTP 200 on all Google keys -> falls back to Cerebras model!
    {
        // Reset trace & clear cooldown on google keys for deterministic test
        trace.lock().unwrap().clear();
        mode.store(2, Ordering::SeqCst);
        let st = paths.load_state().unwrap();
        assert_eq!(st.usage.total_requests, 1);
    }
    let res2 = client
        .post(format!("http://{router_addr}/v1/chat/completions"))
        .bearer_auth(&local_token)
        .header("x-arccode-session", "stable-sess-01")
        .json(&json!({
            "model": "combo/orq-test",
            "messages": [{ "role": "user", "content": "hola2" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res2.status(), StatusCode::OK);
    assert_eq!(res2.headers().get("x-arccode-provider").unwrap(), "cerebras");
    assert_eq!(res2.headers().get("x-arccode-model").unwrap(), "llama-3.3-70b");
    assert_eq!(res2.headers().get("x-arccode-model-fallbacks").unwrap(), "1");
    let body2: Value = res2.json().await.unwrap();
    assert_eq!(
        body2.pointer("/choices/0/message/content").and_then(Value::as_str),
        Some("fallback-from-cerebras")
    );
    let recorded = trace.lock().unwrap().clone();
    assert!(recorded.iter().all(|line| !line.contains("cerebras") || line.contains("llama-3.3-70b")));
    assert!(recorded.iter().filter(|l| l.starts_with("google:")).all(|l| l.contains("sess=stable-sess-01")));

    // Scenario 3: Client cancellation/abort must NOT trigger upstream retries.
    mode.store(3, Ordering::SeqCst);
    cancel_hits.store(0, Ordering::SeqCst);
    cancel_hit_started.store(false, Ordering::SeqCst);
    let _ = client
        .post(format!("http://{router_addr}/v1/chat/completions"))
        .bearer_auth(&local_token)
        .timeout(Duration::from_millis(120))
        .json(&json!({
            "model": "google/gemini-2.5-pro",
            "messages": [{ "role": "user", "content": "abort-me" }]
        }))
        .send()
        .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(cancel_hits.load(Ordering::SeqCst), 1);

    router_handle.abort();
    up_handle.abort();
    let _ = fs::remove_dir_all(&paths.arcapp_home);
}

#[tokio::test]
async fn revolver_marks_401_as_invalid_key_without_poisoning_second_key() {
    let paths = temp_paths("401-sep");
    let vault = Arc::new(MemoryVault::new());

    let upstream_mock = Router::new().route(
        "/google-chat",
        post(|headers: axum::http::HeaderMap| async move {
            let auth = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if auth.contains("bad-key-1") {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "error": { "code": 401, "message": "API key not valid" } })),
                )
            } else {
                (
                    StatusCode::OK,
                    Json(json!({
                        "choices": [{ "message": { "content": "ok-from-key2" } }],
                        "usage": { "prompt_tokens": 3, "completion_tokens": 2 }
                    })),
                )
            }
        }),
    );

    let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up_listener.local_addr().unwrap();
    let up_handle = tokio::spawn(async move {
        let _ = axum::serve(up_listener, upstream_mock).await;
    });

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "google".to_owned(),
        EndpointOverrides {
            models_url: None,
            chat_url: Some(format!("http://{up_addr}/google-chat")),
        },
    );

    let local_token = ensure_local_token(&paths, vault.as_ref()).unwrap();
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register(&local_token);

    let app = Arc::new(AppServerState {
        paths: paths.clone(),
        vault: vault.clone(),
        http_client: Client::new(),
        state: Arc::new(RwLock::new(RouterState::default())),
        redactor,
        local_token: local_token.clone(),
        endpoint_overrides: overrides,
        models_dev_url: None,
        probe_timeout: Duration::from_secs(2),
        keepalive_interval: Duration::from_secs(15),
    });

    add_key_core(&app, "google", "bad-key-1-secret", Some("1ra API".into()), true)
        .await
        .unwrap();
    add_key_core(&app, "google", "good-key-2-secret", Some("2da API".into()), true)
        .await
        .unwrap();

    let router_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let router_addr = router_listener.local_addr().unwrap();
    let app_for_router = app.clone();
    let router_handle = tokio::spawn(async move {
        let _ = axum::serve(router_listener, build_router(app_for_router)).await;
    });

    let res = Client::new()
        .post(format!("http://{router_addr}/v1/chat/completions"))
        .bearer_auth(&local_token)
        .json(&json!({
            "model": "google/gemini-2.5-pro",
            "messages": [{ "role": "user", "content": "hola" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = res.json().await.unwrap();
    assert_eq!(
        body.pointer("/choices/0/message/content").and_then(Value::as_str),
        Some("ok-from-key2")
    );

    let st = app.state.read().unwrap();
    let keys = &st.providers["google"].keys;
    assert_eq!(keys[0].status, KeyStatus::InvalidKey);
    assert!(keys[0].cooldown_until_ms.is_none());
    assert_eq!(keys[1].status, KeyStatus::Active);

    router_handle.abort();
    up_handle.abort();
    let _ = fs::remove_dir_all(&paths.arcapp_home);
}

#[tokio::test]
async fn revolver_streams_sse_with_keepalive_during_reasoning_pause() {
    use axum::body::Body;
    use bytes::Bytes;

    let paths = temp_paths("sse-keepalive");
    let vault = Arc::new(MemoryVault::new());

    let upstream_mock = Router::new().route(
        "/cerebras-chat",
        post(|| async move {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
            tokio::spawn(async move {
                let _ = tx
                    .send(Ok(Bytes::from_static(
                        b"data: {\"choices\":[{\"delta\":{\"content\":\"hola \"}}]}\n\n",
                    )))
                    .await;
                // Pause longer than the test keepalive interval so an SSE keepalive comment is emitted.
                tokio::time::sleep(Duration::from_millis(260)).await;
                let _ = tx
                    .send(Ok(Bytes::from_static(
                        b"data: {\"choices\":[{\"delta\":{\"content\":\"mundo\"}}]}\n\ndata: [DONE]\n\n",
                    )))
                    .await;
            });
            axum::response::Response::builder()
                .status(StatusCode::OK)
                .header(axum::http::header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx)))
                .unwrap()
        }),
    );

    let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up_listener.local_addr().unwrap();
    let up_handle = tokio::spawn(async move {
        let _ = axum::serve(up_listener, upstream_mock).await;
    });

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "cerebras".to_owned(),
        EndpointOverrides {
            models_url: None,
            chat_url: Some(format!("http://{up_addr}/cerebras-chat")),
        },
    );

    let local_token = ensure_local_token(&paths, vault.as_ref()).unwrap();
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register(&local_token);

    let app = Arc::new(AppServerState {
        paths: paths.clone(),
        vault: vault.clone(),
        http_client: Client::new(),
        state: Arc::new(RwLock::new(RouterState::default())),
        redactor,
        local_token: local_token.clone(),
        endpoint_overrides: overrides,
        models_dev_url: None,
        probe_timeout: Duration::from_secs(2),
        keepalive_interval: Duration::from_millis(90),
    });

    add_key_core(&app, "cerebras", "csk-stream-key-123456", Some("1ra API".into()), true)
        .await
        .unwrap();

    let router_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let router_addr = router_listener.local_addr().unwrap();
    let router_handle = tokio::spawn(async move {
        let _ = axum::serve(router_listener, build_router(app)).await;
    });

    let res = Client::new()
        .post(format!("http://{router_addr}/v1/chat/completions"))
        .bearer_auth(&local_token)
        .json(&json!({
            "model": "cerebras/llama-3.3-70b",
            "stream": true,
            "messages": [{ "role": "user", "content": "stream" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.text().await.unwrap();
    assert!(body.contains("hola "));
    assert!(body.contains(": arccode-keepalive"));
    assert!(body.contains("mundo"));
    assert!(body.contains("[DONE]"));

    router_handle.abort();
    up_handle.abort();
    let _ = fs::remove_dir_all(&paths.arcapp_home);
}


// =============================================================================================
// Checkpoint 1: per-API selection, validation, Ollama, orchestrators, queueing, audit
// =============================================================================================

use crate::state::{LOCAL_OLLAMA_KEY_ID, ProbedModel};
use std::net::SocketAddr;
use tokio::task::JoinHandle;

async fn spawn_mock(app: Router) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, handle)
}

struct TestEnv {
    app: Arc<AppServerState>,
    addr: SocketAddr,
    token: String,
    paths: AppPaths,
    client: Client,
    handles: Vec<JoinHandle<()>>,
}

async fn make_env_with_state(
    tag: &str,
    overrides: BTreeMap<String, EndpointOverrides>,
    keepalive: Duration,
    initial: RouterState,
) -> TestEnv {
    let paths = temp_paths(tag);
    let vault = Arc::new(MemoryVault::new());
    let (md_addr, h0) = spawn_mock(
        Router::new().route("/models-dev.json", get(|| async { Json(json!({})) })),
    )
    .await;
    let local_token = ensure_local_token(&paths, vault.as_ref()).unwrap();
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register(&local_token);
    let app = Arc::new(AppServerState {
        paths: paths.clone(),
        vault,
        http_client: Client::new(),
        state: Arc::new(RwLock::new(initial)),
        redactor,
        local_token: local_token.clone(),
        endpoint_overrides: overrides,
        models_dev_url: Some(format!("http://{md_addr}/models-dev.json")),
        probe_timeout: Duration::from_secs(2),
        keepalive_interval: keepalive,
    });
    let (addr, h1) = spawn_mock(build_router(app.clone())).await;
    TestEnv {
        app,
        addr,
        token: local_token,
        paths,
        client: Client::new(),
        handles: vec![h0, h1],
    }
}

async fn make_env(tag: &str, overrides: BTreeMap<String, EndpointOverrides>) -> TestEnv {
    make_env_with_state(tag, overrides, Duration::from_secs(15), RouterState::default()).await
}

fn ov(models: Option<String>, chat: Option<String>) -> EndpointOverrides {
    EndpointOverrides {
        models_url: models,
        chat_url: chat,
    }
}

impl TestEnv {
    async fn req(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        extra: &[(&str, &str)],
    ) -> (u16, reqwest::header::HeaderMap, Value) {
        let mut rb = self
            .client
            .request(method, format!("http://{}{path}", self.addr))
            .bearer_auth(&self.token);
        for (k, v) in extra {
            rb = rb.header(*k, *v);
        }
        if let Some(b) = body {
            rb = rb.json(&b);
        }
        let res = rb.send().await.unwrap();
        let status = res.status().as_u16();
        let headers = res.headers().clone();
        let text = res.text().await.unwrap_or_default();
        let val = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
        (status, headers, val)
    }

    async fn get_json(&self, path: &str) -> Value {
        self.req(reqwest::Method::GET, path, None, &[]).await.2
    }

    async fn post_json(&self, path: &str, body: Value) -> (u16, Value) {
        let (s, _, v) = self.req(reqwest::Method::POST, path, Some(body), &[]).await;
        (s, v)
    }

    async fn chat(
        &self,
        model: &str,
        extra: &[(&str, &str)],
        extra_body: Value,
    ) -> (u16, reqwest::header::HeaderMap, Value) {
        let mut body = json!({
            "model": model,
            "messages": [{ "role": "user", "content": "hola" }]
        });
        if let (Some(b), Some(e)) = (body.as_object_mut(), extra_body.as_object()) {
            for (k, v) in e {
                b.insert(k.clone(), v.clone());
            }
        }
        self.req(reqwest::Method::POST, "/v1/chat/completions", Some(body), extra)
            .await
    }

    async fn add_key(&self, provider: &str, secret: &str) -> String {
        let res = add_key_core(&self.app, provider, secret, None, true)
            .await
            .unwrap();
        res["key_id"].as_str().unwrap().to_owned()
    }

    fn set_models(&self, provider: &str, key_id: &str, models: Vec<ProbedModel>) {
        let mut st = self.app.state.write().unwrap();
        let rec = st
            .providers
            .get_mut(provider)
            .unwrap()
            .keys
            .iter_mut()
            .find(|k| k.key_id == key_id)
            .unwrap();
        rec.models = models;
        rec.status = KeyStatus::Active;
        drop(st);
        self.app.persist_and_sync(None).unwrap();
    }

    fn cleanup(self) {
        for h in &self.handles {
            h.abort();
        }
        let _ = fs::remove_dir_all(&self.paths.arcapp_home);
    }
}

fn pm(id: &str, ctx: Option<u64>, reasoning: bool) -> ProbedModel {
    ProbedModel {
        id: id.to_owned(),
        name: id.to_owned(),
        status: ModelProbeStatus::Ok,
        status_label: "0.1s".to_owned(),
        latency_ms: Some(10),
        context_limit: ctx,
        output_limit: Some(4096),
        tools_supported: true,
        reasoning_supported: reasoning,
        checked_at: chrono::Utc::now(),
    }
}

fn ok_chat_json(text: &str) -> Value {
    json!({
        "choices": [{ "message": { "role": "assistant", "content": text } }],
        "usage": { "prompt_tokens": 7, "completion_tokens": 3 }
    })
}

#[test]
fn key_prefix_rejects_foreign_provider_but_not_unprefixed_providers() {
    use crate::providers::validate_key_prefix;
    assert!(validate_key_prefix("google", "AIzaSyExampleKey123456789").is_ok());
    assert!(validate_key_prefix("openrouter", "sk-or-v1-abcdef0123456789").is_ok());
    assert!(validate_key_prefix("groq", "gsk_abcdef0123456789").is_ok());
    assert!(validate_key_prefix("cerebras", "csk-abcdef0123456789").is_ok());
    assert!(validate_key_prefix("nvidia-nim", "nvapi-abcdef0123456789").is_ok());

    let err = validate_key_prefix("google", "gsk_abcdef0123456789").unwrap_err();
    assert!(err.starts_with("[invalid_key_prefix]"), "{err}");
    assert!(validate_key_prefix("mistral", "AIzaSyExampleKey123456789").is_err());
    assert!(validate_key_prefix("cerebras", "sk-or-v1-abcdef0123456789").is_err());
    // Providers with no guaranteed prefix accept anything that is not another provider's prefix.
    assert!(validate_key_prefix("mistral", "plain-token-without-prefix").is_ok());
    assert!(validate_key_prefix("sambanova", "9f2c-uuid-like-token").is_ok());
}

#[tokio::test]
async fn invalid_prefix_and_401_keys_are_rejected_before_vault_and_state_are_written() {
    let (up, h) = spawn_mock(
        Router::new()
            .route(
                "/models",
                get(|| async {
                    (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({ "error": { "message": "bad key" } })),
                    )
                }),
            )
            .route("/chat", post(|| async { Json(ok_chat_json("x")) })),
    )
    .await;
    let mut o = BTreeMap::new();
    o.insert(
        "cerebras".to_owned(),
        ov(Some(format!("http://{up}/models")), Some(format!("http://{up}/chat"))),
    );
    let env = make_env("reject", o).await;

    // Prefix of another provider (HTTP level).
    let (s, v) = env
        .post_json(
            "/api/v1/providers/google/keys",
            json!({ "api_key": "gsk_abcdef0123456789abcdef" }),
        )
        .await;
    assert_eq!(s, 400);
    assert_eq!(v["error"]["code"], "invalid_key_prefix");

    // 401 from the provider (HTTP level): rejected, nothing stored.
    let (s, v) = env
        .post_json(
            "/api/v1/providers/cerebras/keys",
            json!({ "api_key": "csk-definitely-bad-key-000111" }),
        )
        .await;
    assert_eq!(s, 400);
    assert_eq!(v["error"]["code"], "invalid_api_key");
    assert!(!v.to_string().contains("csk-definitely-bad-key"));

    let targets = env.app.vault.list_targets("ARCapp/ArcCode/").unwrap();
    assert!(
        targets.iter().all(|t| !t.contains("/provider/")),
        "no provider key may reach Credential Manager: {targets:?}"
    );
    assert!(env.app.state.read().unwrap().providers.is_empty());
    assert!(!dir_contains_string(&env.paths.arcapp_home, "csk-definitely-bad-key"));

    // Same key through the core API.
    let err = add_key_core(&env.app, "cerebras", "csk-definitely-bad-key-000111", None, false)
        .await
        .unwrap_err();
    assert!(err.starts_with("[invalid_api_key]"), "{err}");

    env.cleanup();
    h.abort();
}

#[tokio::test]
async fn valid_key_is_verified_and_duplicates_are_rejected() {
    let (up, h) = spawn_mock(
        Router::new()
            .route("/models", get(|| async { Json(json!({ "data": [{ "id": "llama" }] })) }))
            .route("/chat", post(|| async { Json(ok_chat_json("pong")) })),
    )
    .await;
    let mut o = BTreeMap::new();
    o.insert(
        "cerebras".to_owned(),
        ov(Some(format!("http://{up}/models")), Some(format!("http://{up}/chat"))),
    );
    let env = make_env("valid", o).await;
    let ok = add_key_core(&env.app, "cerebras", "csk-valid-key-0123456789", None, false)
        .await
        .unwrap();
    assert_eq!(ok["validation"], "verified");
    let dup = add_key_core(&env.app, "cerebras", "csk-valid-key-0123456789", None, false)
        .await
        .unwrap_err();
    assert!(dup.starts_with("[duplicate_key]"), "{dup}");
    assert!(
        add_key_core(&env.app, "ollama", "whatever-key-123456", None, true)
            .await
            .unwrap_err()
            .starts_with("[local_provider]")
    );
    env.cleanup();
    h.abort();
}

#[tokio::test]
async fn ollama_keyless_lists_models_streams_sse_and_reports_offline() {
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hola\"}}]}\n\n\
               data: {\"choices\":[],\"usage\":{\"prompt_tokens\":21,\"completion_tokens\":8}}\n\n\
               data: [DONE]\n\n";
    let (up, h) = spawn_mock(
        Router::new()
            .route(
                "/api/tags",
                get(|| async {
                    Json(json!({ "models": [{ "name": "qwen2.5-coder:7b" }, { "name": "llama3.2:3b" }] }))
                }),
            )
            .route(
                "/chat",
                post(move || async move {
                    axum::response::Response::builder()
                        .status(StatusCode::OK)
                        .header(axum::http::header::CONTENT_TYPE, "text/event-stream")
                        .body(axum::body::Body::from(sse))
                        .unwrap()
                }),
            ),
    )
    .await;
    let mut o = BTreeMap::new();
    o.insert(
        "ollama".to_owned(),
        ov(Some(format!("http://{up}/api/tags")), Some(format!("http://{up}/chat"))),
    );
    let env = make_env("ollama", o).await;

    // 1) Never refreshed (no virtual key in state): keyless streaming must still work.
    let res = env
        .client
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth(&env.token)
        .header("x-arccode-session", "sess-ollama")
        .json(&json!({
            "model": "ollama/qwen2.5-coder:7b",
            "stream": true,
            "messages": [{ "role": "user", "content": "hola" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers().get("x-arccode-provider").unwrap(), "ollama");
    let body = res.text().await.unwrap();
    assert!(body.contains("hola") && body.contains("[DONE]"));
    // Final usage chunk is parsed after the stream ends.
    let mut parsed = false;
    for _ in 0..40 {
        {
            let st = env.app.state.read().unwrap();
            if st.audit.iter().any(|e| e.provider == "ollama" && e.prompt_tokens == 21 && e.completion_tokens == 8) {
                assert_eq!(st.usage.total_requests, 1);
                assert!(st.usage.total_prompt_tokens >= 21);
                parsed = true;
            }
        }
        if parsed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(parsed, "stream usage must populate UsageTotals + audit");

    // 2) Refresh with ZERO cloud keys: Ollama appears through a virtual local key.
    let summary = refresh_provider_core(&env.app, "ollama", false).await.unwrap();
    assert_eq!(summary.green_models, 2);
    let view = env.get_json("/api/v1/providers").await;
    let ollama = view["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "ollama")
        .unwrap();
    assert_eq!(ollama["configured"], true);
    assert_eq!(ollama["keys"][0]["key_id"], LOCAL_OLLAMA_KEY_ID);
    assert_eq!(ollama["keys"][0]["virtual"], true);
    assert_eq!(ollama["keys"][0]["models"].as_array().unwrap().len(), 2);
    let models = env.get_json("/v1/models").await;
    assert!(models["data"].as_array().unwrap().iter().any(|m| m["id"] == "ollama/llama3.2:3b"));
    let oc = fs::read_to_string(&env.paths.opencode_config_file).unwrap();
    assert!(oc.contains("ollama/qwen2.5-coder:7b"));
    // The virtual key can never be deleted and never touches the vault.
    let (s, _, _) = env
        .req(
            reqwest::Method::DELETE,
            &format!("/api/v1/providers/ollama/keys/{LOCAL_OLLAMA_KEY_ID}"),
            None,
            &[],
        )
        .await;
    assert_eq!(s, 400);

    // 3) Ollama goes offline: last known models are preserved and the catalog is flagged offline.
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let snapshot = env.app.state.read().unwrap().clone();
    let mut o2 = BTreeMap::new();
    o2.insert(
        "ollama".to_owned(),
        ov(
            Some(format!("http://127.0.0.1:{dead}/api/tags")),
            Some(format!("http://127.0.0.1:{dead}/chat")),
        ),
    );
    let env2 = make_env_with_state("ollama-off", o2, Duration::from_secs(15), snapshot).await;
    let summary = refresh_provider_core(&env2.app, "ollama", false).await.unwrap();
    assert!(summary.offline);
    assert_eq!(summary.green_models, 2);
    {
        let st = env2.app.state.read().unwrap();
        let p = &st.providers["ollama"];
        assert!(p.catalog_offline);
        assert!(p.catalog_error.as_deref().unwrap().starts_with("[offline]"));
        assert_eq!(p.keys[0].models.len(), 2);
    }
    let (s, _, v) = env2.chat("ollama/llama3.2:3b", &[], json!({})).await;
    assert_eq!(s, 503);
    assert_eq!(v["error"]["type"], "local_provider_offline");

    env.cleanup();
    env2.cleanup();
    h.abort();
}

#[tokio::test]
async fn per_api_selection_copy_and_unknown_model_rejection() {
    let (up, h) = spawn_mock(Router::new().route(
        "/models",
        get(|| async { Json(json!({ "data": [{ "id": "llama" }, { "id": "qwen" }, { "id": "glm" }] })) }),
    ))
    .await;
    let mut o = BTreeMap::new();
    o.insert("cerebras".to_owned(), ov(Some(format!("http://{up}/models")), None));
    let env = make_env("selection", o).await;
    let k1 = env.add_key("cerebras", "csk-selection-key-one-1111").await;
    let k2 = env.add_key("cerebras", "csk-selection-key-two-2222").await;

    let base = format!("/api/v1/providers/cerebras/keys/{k1}");
    let (s, v) = env
        .post_json(&format!("{base}/selection"), json!({ "models": ["llama", "qwen"] }))
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["selected_models"], json!(["llama", "qwen"]));
    let (s, v) = env
        .post_json(&format!("{base}/selection"), json!({ "model_id": "glm", "enabled": true }))
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["selected_models"], json!(["glm", "llama", "qwen"]));
    let (s, v) = env
        .post_json(&format!("{base}/selection"), json!({ "model_id": "qwen", "enabled": false }))
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["selected_models"], json!(["glm", "llama"]));
    let (s, v) = env
        .post_json(&format!("{base}/selection"), json!({ "model_id": "ghost-model" }))
        .await;
    assert_eq!(s, 400);
    assert_eq!(v["error"]["code"], "unknown_model");

    let (s, v) = env
        .post_json(
            &format!("{base}/copy-selection"),
            json!({ "target_key_ids": [k2.clone()] }),
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["copied"][0]["copied"], 2);

    let view = env.get_json("/api/v1/providers").await;
    let cerebras = view["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "cerebras")
        .unwrap();
    for key in cerebras["keys"].as_array().unwrap() {
        assert_eq!(key["selected_models"], json!(["glm", "llama"]));
        let selected_flags = key["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["selected"] == true)
            .count();
        assert_eq!(selected_flags, 2);
    }
    // Persisted to state.json.
    let st = env.paths.load_state().unwrap();
    assert_eq!(st.providers["cerebras"].keys[1].selected_models.len(), 2);

    env.cleanup();
    h.abort();
}

#[test]
fn model_targets_deserialize_legacy_strings_legacy_objects_and_new_objects() {
    let legacy = json!({
        "combos": [{
            "id": "a", "name": "A", "role": "worker", "thinking": "medium",
            "models": [
                { "provider": "google", "model": "gemini-2.5-pro" },
                "cerebras/llama",
                { "provider": "cerebras", "key_id": "k-1", "model_id": "qwen" }
            ],
            "updated_at": "2026-01-01T00:00:00Z"
        }],
        "providers": { "cerebras": { "keys": [{
            "key_id": "k1", "label": "1ra API", "fingerprint": "x", "credential_target": "t",
            "created_at": "2026-01-01T00:00:00Z"
        }] } }
    });
    let st: RouterState = serde_json::from_value(legacy).unwrap();
    let models = &st.combos[0].models;
    assert_eq!(models[0].model, "gemini-2.5-pro");
    assert!(models[0].key_id.is_none());
    assert_eq!(models[1].provider, "cerebras");
    assert_eq!(models[2].key_id.as_deref(), Some("k-1"));
    assert!(st.providers["cerebras"].keys[0].selected_models.is_empty());
    assert!(st.orchestrators.is_empty() && st.audit.is_empty());
    let out = serde_json::to_value(&models[2]).unwrap();
    assert_eq!(out["model"], "qwen");
    assert_eq!(out["model_id"], "qwen");
    assert_eq!(out["key_id"], "k-1");
}

#[tokio::test]
async fn deleting_a_key_reports_impact_and_leaves_combos_with_missing_api() {
    let (up, h) = spawn_mock(Router::new().route(
        "/models",
        get(|| async { Json(json!({ "data": [{ "id": "llama" }] })) }),
    ))
    .await;
    let mut o = BTreeMap::new();
    o.insert("cerebras".to_owned(), ov(Some(format!("http://{up}/models")), None));
    let env = make_env("impact", o).await;
    let k1 = env.add_key("cerebras", "csk-impact-key-one-1111").await;
    let k2 = env.add_key("cerebras", "csk-impact-key-two-2222").await;

    // Backwards compatible payload (strings + role) AND new targets payload.
    let (s, _) = env
        .post_json(
            "/api/v1/combos",
            json!({ "id": "legacy", "name": "Legacy", "role": "orchestrator",
                    "models": ["cerebras/llama"], "thinking": "high" }),
        )
        .await;
    assert_eq!(s, 200);
    let (s, v) = env
        .post_json(
            "/api/v1/combos",
            json!({ "id": "pinned", "name": "Pinned",
                    "targets": [{ "provider": "cerebras", "key_id": k1, "model_id": "llama" }] }),
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["combo"]["missing_api"], false);
    assert_eq!(v["combo"]["total_apis"], 1);
    assert_eq!(v["combo"]["active_apis"], 1);

    let (s, _, imp) = env
        .req(reqwest::Method::GET, &format!("/api/v1/providers/cerebras/keys/{k1}/impact"), None, &[])
        .await;
    assert_eq!(s, 200);
    assert_eq!(imp["affected_combos"].as_array().unwrap().len(), 1);
    assert_eq!(imp["affected_combos"][0]["id"], "pinned");
    assert_eq!(imp["last_key_of_provider"], false);

    // dry_run does not delete.
    let (_, _, dry) = env
        .req(
            reqwest::Method::DELETE,
            &format!("/api/v1/providers/cerebras/keys/{k1}?dry_run=1"),
            None,
            &[],
        )
        .await;
    assert_eq!(dry["dry_run"], true);
    assert_eq!(env.app.state.read().unwrap().providers["cerebras"].keys.len(), 2);

    let (s, _, del) = env
        .req(
            reqwest::Method::DELETE,
            &format!("/api/v1/providers/cerebras/keys/{k1}"),
            None,
            &[],
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(del["removed"], true);
    assert_eq!(del["affected_combos"][0]["id"], "pinned");

    let combos = env.get_json("/api/v1/combos").await;
    let pinned = combos["combos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "pinned")
        .unwrap();
    assert_eq!(pinned["missing_api"], true);
    assert_eq!(pinned["models"].as_array().unwrap().len(), 1, "combo stays intact");
    let legacy = combos["combos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "legacy")
        .unwrap();
    assert_eq!(legacy["missing_api"], false);

    let (s, _, v) = env.chat("combo/pinned", &[], json!({})).await;
    assert_eq!(s, 409);
    assert_eq!(v["error"]["code"], "missing_api");
    let _ = k2;
    env.cleanup();
    h.abort();
}

#[tokio::test]
async fn orchestrator_crud_shared_key_conflict_models_and_ghost_cleanup() {
    let phase = Arc::new(AtomicUsize::new(1));
    let p2 = phase.clone();
    let (up, h) = spawn_mock(Router::new().route(
        "/models",
        get(move || {
            let p = p2.clone();
            async move {
                if p.load(Ordering::SeqCst) == 1 {
                    Json(json!({ "data": [{ "id": "llama" }, { "id": "qwen" }] }))
                } else {
                    Json(json!({ "data": [{ "id": "llama" }] }))
                }
            }
        }),
    ))
    .await;
    let mut o = BTreeMap::new();
    o.insert("cerebras".to_owned(), ov(Some(format!("http://{up}/models")), None));
    let env = make_env("orch-crud", o).await;
    let k1 = env.add_key("cerebras", "csk-orch-crud-key-one-111").await;
    let k2 = env.add_key("cerebras", "csk-orch-crud-key-two-222").await;
    for k in [&k1, &k2] {
        env.set_models("cerebras", k, vec![pm("llama", Some(64_000), true), pm("qwen", Some(32_000), false)]);
    }
    let t = |k: &str, m: &str| json!({ "provider": "cerebras", "key_id": k, "model_id": m });

    // Same API on both sides -> 409 shared_key_conflict (user must opt in to queueing).
    let (s, v) = env
        .post_json(
            "/api/v1/orchestrators",
            json!({ "name": "Equipo", "orchestrators": [t(&k1, "llama")], "workers": [t(&k1, "qwen")] }),
        )
        .await;
    assert_eq!(s, 409);
    assert_eq!(v["error"]["code"], "shared_key_conflict");
    assert_eq!(v["error"]["conflicts"][0]["key_id"], k1);
    assert!(env.app.state.read().unwrap().orchestrators.is_empty());

    // Opt-in: allowed, flagged as sequential queue.
    let (s, v) = env
        .post_json(
            "/api/v1/orchestrators",
            json!({ "name": "Equipo", "allow_shared_key": true,
                    "orchestrators": [t(&k1, "llama")], "workers": [t(&k1, "qwen")] }),
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["sequential_queue"], true);
    assert_eq!(v["orchestrator"]["id"], "equipo");

    // Distinct APIs: no conflict. Same id => update. Unknown model => 400.
    let (s, v) = env
        .post_json(
            "/api/v1/orchestrators",
            json!({ "id": "equipo", "name": "Equipo", "favorite": true, "thinking": "high",
                    "orchestrators": [t(&k1, "llama")],
                    "workers": [t(&k2, "llama"), t(&k2, "qwen")] }),
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["sequential_queue"], false);
    assert_eq!(v["orchestrator"]["favorite"], true);
    assert_eq!(env.app.state.read().unwrap().orchestrators.len(), 1);
    let (s, v) = env
        .post_json(
            "/api/v1/orchestrators",
            json!({ "name": "Malo", "orchestrators": [t(&k1, "llama")], "workers": [t(&k2, "nope")] }),
        )
        .await;
    assert_eq!(s, 400);
    assert_eq!(v["error"]["code"], "unknown_model");

    // Listed in /v1/models and opencode.json with dynamic reasoning capability.
    let models = env.get_json("/v1/models").await;
    let ids: Vec<&str> = models["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"orch/equipo") && ids.contains(&"orch-worker/equipo"));
    let oc: Value = serde_json::from_str(&fs::read_to_string(&env.paths.opencode_config_file).unwrap()).unwrap();
    let m = &oc["providers"]["arccode-revolver"]["models"];
    assert_eq!(m["orch/equipo"]["capabilities"]["reasoning"]["supported"], true);
    assert_eq!(m["orch/equipo"]["capabilities"]["reasoning"]["effort"], json!(["low", "medium", "high"]));
    assert_eq!(m["orch/equipo"]["limit"]["context"], 64_000);
    assert_eq!(m["orch-worker/equipo"]["limit"]["context"], 32_000);
    // Workers include a reasoning model -> supported; a pool with only non-reasoning is not.
    env.post_json(
        "/api/v1/orchestrators",
        json!({ "id": "plain", "name": "Plain", "orchestrators": [t(&k1, "qwen")], "workers": [t(&k2, "qwen")] }),
    )
    .await;
    let oc: Value = serde_json::from_str(&fs::read_to_string(&env.paths.opencode_config_file).unwrap()).unwrap();
    let plain = &oc["providers"]["arccode-revolver"]["models"]["orch/plain"]["capabilities"]["reasoning"];
    assert_eq!(plain["supported"], false);
    assert!(plain.get("effort").is_none());

    // Favorite endpoint + status.
    let (s, _) = env
        .post_json("/api/v1/orchestrators/equipo/favorite", json!({ "enabled": false }))
        .await;
    assert_eq!(s, 200);
    let status = env.get_json("/api/v1/orchestrators/equipo/status").await;
    assert_eq!(status["workers_total"], 1);
    assert_eq!(status["orchestrator_has_quota"], true);
    assert_eq!(status["all_workers_cooling"], false);

    // Catalog shrinks: the ghost model is removed from the orchestrator and reported.
    phase.store(2, Ordering::SeqCst);
    let (s, v) = env.post_json("/api/v1/providers/cerebras/refresh?skip_probe=true", json!({})).await;
    assert_eq!(s, 200);
    assert!(v["removed_ghost_models"].as_u64().unwrap() >= 1);
    let affected: Vec<&str> = v["affected_orchestrators"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(affected.contains(&"equipo") && affected.contains(&"plain"));
    {
        let st = env.app.state.read().unwrap();
        let eq = st.orchestrators.iter().find(|o| o.id == "equipo").unwrap();
        assert_eq!(eq.workers.len(), 1);
        assert_eq!(eq.workers[0].model, "llama");
    }

    let (s, _, v) = env
        .req(reqwest::Method::DELETE, "/api/v1/orchestrators/equipo", None, &[])
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["removed"], true);
    env.cleanup();
    h.abort();
}

fn tracking_chat_router(
    in_flight: Arc<AtomicUsize>,
    max_in_flight: Arc<AtomicUsize>,
    auths: Arc<Mutex<Vec<String>>>,
    delay_ms: u64,
) -> Router {
    Router::new().route(
        "/chat",
        post(move |headers: axum::http::HeaderMap| {
            let in_flight = in_flight.clone();
            let max_in_flight = max_in_flight.clone();
            let auths = auths.clone();
            async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                auths.lock().unwrap().push(auth);
                let cur = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                max_in_flight.fetch_max(cur, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                in_flight.fetch_sub(1, Ordering::SeqCst);
                Json(ok_chat_json("done"))
            }
        }),
    )
}

#[tokio::test]
async fn shared_api_calls_queue_sequentially_while_distinct_apis_run_in_parallel() {
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let auths = Arc::new(Mutex::new(Vec::new()));
    let (up, h) = spawn_mock(tracking_chat_router(
        in_flight.clone(),
        max_in_flight.clone(),
        auths.clone(),
        220,
    ))
    .await;
    let mut o = BTreeMap::new();
    o.insert("cerebras".to_owned(), ov(None, Some(format!("http://{up}/chat"))));
    let env = Arc::new(make_env("queue", o).await);
    let k1 = env.add_key("cerebras", "csk-queue-key-ONE-1111111").await;
    let k2 = env.add_key("cerebras", "csk-queue-key-TWO-2222222").await;
    for k in [&k1, &k2] {
        env.set_models("cerebras", k, vec![pm("llama", Some(64_000), false)]);
    }
    let pinned = |k: &str| json!({ "provider": "cerebras", "key_id": k, "model_id": "llama" });
    let implicit = json!({ "provider": "cerebras", "model_id": "llama" });

    // A) workers share ONE api (k2): two parallel worker calls must be serialized.
    let (s, _) = env
        .post_json(
            "/api/v1/orchestrators",
            json!({ "id": "a", "name": "A", "orchestrators": [pinned(&k1)], "workers": [pinned(&k2)] }),
        )
        .await;
    assert_eq!(s, 200);
    let run_pair = |model: &'static str| {
        let env = env.clone();
        async move {
            let e1 = env.clone();
            let t1 = tokio::spawn(async move { e1.chat(model, &[], json!({})).await });
            tokio::time::sleep(Duration::from_millis(60)).await;
            let e2 = env.clone();
            let t2 = tokio::spawn(async move { e2.chat(model, &[], json!({})).await });
            (t1.await.unwrap(), t2.await.unwrap())
        }
    };
    let (r1, r2) = run_pair("orch-worker/a").await;
    assert_eq!(r1.0, 200);
    assert_eq!(r2.0, 200);
    assert_eq!(max_in_flight.load(Ordering::SeqCst), 1, "same api => sequential queue");
    let queued: u64 = r2.1.get("x-arccode-queued-ms").unwrap().to_str().unwrap().parse().unwrap();
    assert!(queued >= 100, "second call must have waited in queue, waited {queued}ms");

    // B) workers span two APIs: parallel, and the orchestrator's own API (k1) is used last.
    max_in_flight.store(0, Ordering::SeqCst);
    auths.lock().unwrap().clear();
    let (s, v) = env
        .post_json(
            "/api/v1/orchestrators",
            json!({ "id": "b", "name": "B", "orchestrators": [pinned(&k1)], "workers": [implicit] }),
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["sequential_queue"], false, "2 enabled keys: no hard conflict");
    // Single call prefers the key the orchestrator is NOT using (k2).
    let (s, _, _) = env.chat("orch-worker/b", &[], json!({})).await;
    assert_eq!(s, 200);
    assert!(auths.lock().unwrap().last().unwrap().contains("TWO"));
    auths.lock().unwrap().clear();
    let (r1, r2) = run_pair("orch-worker/b").await;
    assert_eq!((r1.0, r2.0), (200, 200));
    assert_eq!(max_in_flight.load(Ordering::SeqCst), 2, "distinct apis => parallel");
    let used = auths.lock().unwrap().clone();
    assert!(used.iter().any(|a| a.contains("ONE")) && used.iter().any(|a| a.contains("TWO")));

    h.abort();
    let env = Arc::try_unwrap(env).ok().expect("single env owner");
    env.cleanup();
}

#[tokio::test]
async fn worker_429_exposes_cooldown_options_solo_mode_and_per_turn_audit() {
    let (up, h) = spawn_mock(Router::new().route(
        "/chat",
        post(|headers: axum::http::HeaderMap| async move {
            let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
            if auth.contains("worker-key") {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    [("retry-after", "60")],
                    Json(json!({ "error": { "code": 429, "message": "rate limit" } })),
                )
                    .into_response()
            } else {
                Json(ok_chat_json("orchestrator-answer")).into_response()
            }
        }),
    ))
    .await;
    use axum::response::IntoResponse;
    let mut o = BTreeMap::new();
    o.insert("cerebras".to_owned(), ov(None, Some(format!("http://{up}/chat"))));
    let env = make_env("cooldown", o).await;
    let k1 = env.add_key("cerebras", "csk-orch-key-111111111").await;
    let k2 = env.add_key("cerebras", "csk-worker-key-22222222").await;
    for k in [&k1, &k2] {
        env.set_models("cerebras", k, vec![pm("llama", Some(64_000), false)]);
    }
    let pinned = |k: &str| json!({ "provider": "cerebras", "key_id": k, "model_id": "llama" });
    let (s, _) = env
        .post_json(
            "/api/v1/orchestrators",
            json!({ "id": "team", "name": "Team", "orchestrators": [pinned(&k1)], "workers": [pinned(&k2)] }),
        )
        .await;
    assert_eq!(s, 200);

    let hdrs = [("x-arccode-session", "s10"), ("x-arccode-subtask", "escribir tests")];
    let (s, h429, v) = env.chat("orch-worker/team", &hdrs, json!({})).await;
    assert_eq!(s, 429);
    assert_eq!(v["error"]["code"], "workers_cooling_down");
    assert_eq!(v["error"]["options"], json!(["wait", "continue_solo", "switch_model"]));
    assert_eq!(v["error"]["orchestrator_has_quota"], true);
    assert_eq!(h429.get("retry-after").unwrap(), "60");

    let status = env.get_json("/api/v1/orchestrators/team/status").await;
    assert_eq!(status["all_workers_cooling"], true);
    assert_eq!(status["workers_in_cooldown"].as_array().unwrap().len(), 1);
    assert_eq!(status["workers_in_cooldown"][0]["key_id"], k2);
    assert!(status["max_cooldown_secs"].as_i64().unwrap() > 0);
    assert_eq!(status["orchestrator_has_quota"], true);
    assert_eq!(status["options"], json!(["wait", "continue_solo", "switch_model"]));

    // "Continuar solo con el Orquestador": same orch-worker model routed through orchestrator targets.
    let solo_hdrs = [
        ("x-arccode-session", "s10"),
        ("x-arccode-subtask", "escribir tests"),
        ("x-arccode-orch-solo", "1"),
    ];
    let (s, hs, v) = env.chat("orch-worker/team", &solo_hdrs, json!({})).await;
    assert_eq!(s, 200);
    assert_eq!(v["choices"][0]["message"]["content"], "orchestrator-answer");
    assert_eq!(hs.get("x-arccode-masked-api").unwrap().to_str().unwrap(), mask_key("csk-orch-key-111111111"));
    // The orchestrator itself keeps working while the workers cool down.
    let (s, _, _) = env.chat("orch/team", &[("x-arccode-session", "s10")], json!({})).await;
    assert_eq!(s, 200);

    // Per-turn audit.
    let audit = env.get_json("/api/v1/audit?session=s10").await;
    let entries = audit["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    let failed = entries.iter().find(|e| e["status"] == "rate_limited").unwrap();
    assert_eq!(failed["role"], "worker");
    assert_eq!(failed["subtask"], "escribir tests");
    assert_eq!(failed["orch_id"], "team");
    let solo = entries.iter().find(|e| e["role"] == "worker_solo").unwrap();
    assert_eq!(solo["status"], "ok");
    assert_eq!(solo["masked_api"], mask_key("csk-orch-key-111111111"));
    assert_eq!(solo["prompt_tokens"], 7);
    assert_eq!(solo["model"], "llama");
    assert!(solo["timestamp_ms"].as_i64().unwrap() > 0);
    assert!(solo.get("latency_ms").is_some());
    let orch_entry = entries.iter().find(|e| e["role"] == "orchestrator").unwrap();
    assert_eq!(orch_entry["session_id"], "s10");
    assert_eq!(audit["totals"]["requests"], 3);
    assert_eq!(audit["totals"]["errors"], 1);
    assert_eq!(env.get_json("/api/v1/audit?session=other").await["entries"].as_array().unwrap().len(), 0);
    assert!(!audit.to_string().contains("csk-orch-key-111111111"));

    env.cleanup();
    h.abort();
}

#[tokio::test]
async fn mixed_thinking_models_strip_reasoning_params_only_for_non_reasoning_candidates() {
    let seen: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let s1 = seen.clone();
    let s2 = seen.clone();
    let (up, h) = spawn_mock(
        Router::new()
            .route(
                "/google",
                post(move |Json(body): Json<Value>| {
                    let s = s1.clone();
                    async move {
                        s.lock().unwrap().push(("google".into(), body));
                        (
                            StatusCode::TOO_MANY_REQUESTS,
                            Json(json!({ "error": { "code": 429, "message": "quota" } })),
                        )
                    }
                }),
            )
            .route(
                "/cerebras",
                post(move |Json(body): Json<Value>| {
                    let s = s2.clone();
                    async move {
                        s.lock().unwrap().push(("cerebras".into(), body));
                        Json(ok_chat_json("standard-answer"))
                    }
                }),
            ),
    )
    .await;
    let mut o = BTreeMap::new();
    o.insert("google".to_owned(), ov(None, Some(format!("http://{up}/google"))));
    o.insert("cerebras".to_owned(), ov(None, Some(format!("http://{up}/cerebras"))));
    let env = make_env("thinking", o).await;
    let gk = env.add_key("google", "AIzaSyMixedThinkingKey1234567890").await;
    let ck = env.add_key("cerebras", "csk-mixed-thinking-key-1234").await;
    env.set_models("google", &gk, vec![pm("gemini-think", Some(1_000_000), true)]);
    env.set_models("cerebras", &ck, vec![pm("llama-plain", Some(128_000), false)]);
    let (s, _) = env
        .post_json(
            "/api/v1/combos",
            json!({ "id": "mix", "name": "Mix", "models": ["google/gemini-think", "cerebras/llama-plain"] }),
        )
        .await;
    assert_eq!(s, 200);

    let (s, hs, v) = env
        .chat(
            "combo/mix",
            &[],
            json!({
                "reasoning_effort": "high",
                "reasoning": { "effort": "high" },
                "thinking": { "type": "enabled", "budget_tokens": 2048 },
                "extra_body": { "thinking": { "type": "enabled" }, "keep_me": 1 }
            }),
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(hs.get("x-arccode-provider").unwrap(), "cerebras");
    assert_eq!(hs.get("x-arccode-model-fallbacks").unwrap(), "1");
    assert_eq!(v["choices"][0]["message"]["content"], "standard-answer");

    let calls = seen.lock().unwrap().clone();
    let google = calls.iter().find(|(p, _)| p == "google").unwrap();
    assert_eq!(google.1["reasoning_effort"], "high", "reasoning model keeps thinking params");
    assert!(google.1.get("thinking").is_some());
    assert!(google.1["extra_body"].get("thinking").is_some());
    let cerebras = calls.iter().find(|(p, _)| p == "cerebras").unwrap();
    for field in ["reasoning_effort", "reasoning", "thinking"] {
        assert!(cerebras.1.get(field).is_none(), "{field} must be stripped for standard models");
    }
    assert!(cerebras.1["extra_body"].get("thinking").is_none());
    assert_eq!(cerebras.1["extra_body"]["keep_me"], 1);
    env.cleanup();
    h.abort();
}

#[test]
fn strip_reasoning_params_drops_empty_extra_body_and_scanner_reads_split_usage() {
    let mut p = json!({ "model": "m", "reasoning_effort": "low", "extra_body": { "thinking": {} } });
    crate::revolver::strip_reasoning_params(&mut p);
    assert_eq!(p, json!({ "model": "m" }));

    let mut sc = crate::revolver::StreamUsageScanner::default();
    sc.feed(b"data: {\"choices\":[{\"delta\":{}}]}\n\ndata: {\"usa");
    assert!(!sc.seen);
    sc.feed(b"ge\":{\"prompt_tokens\":12,\"completion_tokens\":34}}\n\ndata: [DONE]");
    sc.finish();
    assert!(sc.seen);
    assert_eq!((sc.prompt, sc.completion), (12, 34));
}

#[tokio::test]
async fn context_window_validation_skips_small_models_or_returns_409() {
    let (up, h) = spawn_mock(
        Router::new()
            .route("/small", post(|| async { Json(ok_chat_json("from-small")) }))
            .route("/big", post(|| async { Json(ok_chat_json("from-big")) })),
    )
    .await;
    let mut o = BTreeMap::new();
    o.insert("cerebras".to_owned(), ov(None, Some(format!("http://{up}/small"))));
    o.insert("google".to_owned(), ov(None, Some(format!("http://{up}/big"))));
    let env = make_env("context", o).await;
    let ck = env.add_key("cerebras", "csk-context-key-0123456789").await;
    let gk = env.add_key("google", "AIzaSyContextKey0123456789012").await;
    env.set_models("cerebras", &ck, vec![pm("tiny", Some(1_000), false)]);
    env.set_models("google", &gk, vec![pm("huge", Some(200_000), false)]);
    env.post_json(
        "/api/v1/combos",
        json!({ "id": "both", "name": "Both", "models": ["cerebras/tiny", "google/huge"] }),
    )
    .await;
    env.post_json(
        "/api/v1/combos",
        json!({ "id": "only-tiny", "name": "OnlyTiny", "models": ["cerebras/tiny"] }),
    )
    .await;
    let big_prompt = json!({ "messages": [{ "role": "user", "content": "x".repeat(8_000) }] });

    // The tiny model is skipped, the big one answers.
    let (s, hs, v) = env.chat("combo/both", &[], big_prompt.clone()).await;
    assert_eq!(s, 200);
    assert_eq!(v["choices"][0]["message"]["content"], "from-big");
    assert_eq!(hs.get("x-arccode-context-skipped").unwrap(), "1");

    // Nothing fits -> 409 context_window_too_small.
    let (s, _, v) = env.chat("combo/only-tiny", &[], big_prompt.clone()).await;
    assert_eq!(s, 409);
    assert_eq!(v["error"]["code"], "context_window_too_small");
    assert!(v["error"]["required_tokens"].as_u64().unwrap() >= 2_000);
    assert_eq!(v["error"]["max_context"], 1_000);

    // An explicit token count header overrides the estimate.
    let (s, _, v) = env
        .chat("combo/only-tiny", &[("x-arccode-prompt-tokens", "10")], big_prompt)
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["choices"][0]["message"]["content"], "from-small");

    // Small prompts are unaffected.
    let (s, _, _) = env.chat("combo/only-tiny", &[], json!({})).await;
    assert_eq!(s, 200);
    let st = env.app.state.read().unwrap();
    assert!(st.audit.iter().any(|e| e.status == "context_window_too_small" && e.http_status == 409));
    drop(st);
    env.cleanup();
    h.abort();
}

#[test]
fn non_chat_models_are_excluded_from_discovery_and_catalog() {
    use crate::catalog::extract_catalog_meta;
    use crate::providers::{is_non_chat_model, parse_provider_models};

    for blocked in [
        "mistral-embed",
        "codestral-embed",
        "mistral-ocr-latest",
        "mistral-ocr-2503",
        "voxtral-mini-latest",
        "voxtral-mini-transcribe-2507",
        "mistral-moderation-latest",
        "gpt-4o-audio-preview",
        "playai-tts",
        "whisper-large-v3",
        "llama-guard-3-8b",
    ] {
        assert!(is_non_chat_model(blocked), "expected {blocked} to be filtered out");
    }

    for allowed in [
        "mistral-small-latest",
        "ministral-8b-latest",
        "mistral-medium-latest",
        "codestral-latest",
        "devstral-small-2505",
    ] {
        assert!(!is_non_chat_model(allowed), "expected {allowed} to remain eligible");
    }

    let mistral_payload = json!({
        "object": "list",
        "data": [
            { "id": "mistral-embed", "capabilities": { "completion_chat": false } },
            { "id": "codestral-embed" },
            { "id": "mistral-ocr-latest", "capabilities": { "completion_chat": false } },
            { "id": "voxtral-mini-latest" },
            { "id": "voxtral-mini-transcribe-2507" },
            { "id": "mistral-moderation-latest" },
            { "id": "mistral-audio-2501" },
            { "id": "mistral-tts-1" },
            { "id": "whisper-large-v3" },
            { "id": "custom-non-chat-tool", "capabilities": { "completion_chat": false } },
            { "id": "mistral-small-latest", "capabilities": { "completion_chat": true } },
            { "id": "ministral-8b-latest", "capabilities": { "completion_chat": true } },
            { "id": "mistral-medium-latest", "capabilities": { "completion_chat": true } },
            { "id": "codestral-latest", "capabilities": { "completion_chat": true } }
        ]
    });
    let parsed = parse_provider_models("mistral", &mistral_payload);
    let ids: Vec<&str> = parsed.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "mistral-small-latest",
            "ministral-8b-latest",
            "mistral-medium-latest",
            "codestral-latest",
        ]
    );

    let models_dev_catalog = json!({
        "mistral": {
            "models": {
                "mistral-embed": { "id": "mistral-embed", "name": "Mistral Embed" },
                "mistral-ocr-latest": { "id": "mistral-ocr-latest", "name": "Mistral OCR" },
                "voxtral-mini-latest": { "id": "voxtral-mini-latest", "name": "Voxtral Mini" },
                "mistral-small-latest": { "id": "mistral-small-latest", "name": "Mistral Small" }
            }
        }
    });
    let (meta, fallback) = extract_catalog_meta(Some(&models_dev_catalog), "mistral");
    assert!(meta.contains_key("mistral-small-latest"));
    assert!(!meta.contains_key("mistral-embed"));
    assert!(!meta.contains_key("mistral-ocr-latest"));
    assert!(!meta.contains_key("voxtral-mini-latest"));
    assert_eq!(fallback.len(), 1);
    assert_eq!(fallback[0].id, "mistral-small-latest");
}

#[tokio::test]
async fn mistral_probe_filters_non_chat_uses_standard_payload_and_keeps_http_errors() {
    let probed_models: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let saw_temperature = Arc::new(AtomicBool::new(false));
    let probed_clone = probed_models.clone();
    let temp_clone = saw_temperature.clone();

    let (up, h) = spawn_mock(
        Router::new()
            .route(
                "/v1/models",
                get(|| async {
                    Json(json!({
                        "object": "list",
                        "data": [
                            { "id": "mistral-embed", "capabilities": { "completion_chat": false } },
                            { "id": "mistral-ocr-latest", "capabilities": { "completion_chat": false } },
                            { "id": "voxtral-mini-latest" },
                            { "id": "voxtral-mini-transcribe-2507" },
                            { "id": "mistral-moderation-latest" },
                            { "id": "mistral-small-latest", "capabilities": { "completion_chat": true } },
                            { "id": "ministral-8b-latest", "capabilities": { "completion_chat": true } },
                            { "id": "mistral-medium-latest", "capabilities": { "completion_chat": true } },
                            { "id": "codestral-latest", "capabilities": { "completion_chat": true } }
                        ]
                    }))
                }),
            )
            .route(
                "/v1/chat/completions",
                post(move |Json(body): Json<Value>| {
                    let probed = probed_clone.clone();
                    let temp_flag = temp_clone.clone();
                    async move {
                        let model = body
                            .get("model")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        if body.get("temperature").is_some() {
                            temp_flag.store(true, Ordering::SeqCst);
                        }
                        probed.lock().unwrap().push(model.clone());
                        match model.as_str() {
                            "mistral-small-latest" | "ministral-8b-latest" | "codestral-latest" => {
                                (StatusCode::OK, Json(ok_chat_json("pong")))
                            }
                            "mistral-medium-latest" => (
                                StatusCode::PAYMENT_REQUIRED,
                                Json(json!({
                                    "object": "error",
                                    "message": "Upgrade workspace to access mistral-medium-latest",
                                    "type": "payment_required",
                                    "code": "1300"
                                })),
                            ),
                            _ => (
                                StatusCode::BAD_REQUEST,
                                Json(json!({ "object": "error", "message": "Unexpected non-chat model" })),
                            ),
                        }
                    }
                }),
            ),
    )
    .await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "mistral".to_owned(),
        ov(
            Some(format!("http://{up}/v1/models")),
            Some(format!("http://{up}/v1/chat/completions")),
        ),
    );
    let env = make_env("mistral-probe", overrides).await;
    let _key_id = env.add_key("mistral", "mistral-live-test-key-0123456789").await;

    let summary = refresh_provider_core(&env.app, "mistral", false)
        .await
        .expect("refresh mistral");
    assert_eq!(summary.discovered_models, 4);
    assert_eq!(summary.green_models, 3);
    assert!(
        !saw_temperature.load(Ordering::SeqCst),
        "Mistral chat probe must not send temperature"
    );

    let probed_list = probed_models.lock().unwrap().clone();
    for forbidden in ["mistral-embed", "mistral-ocr-latest", "voxtral-mini-latest", "mistral-moderation-latest"] {
        assert!(
            !probed_list.iter().any(|m| m == forbidden),
            "non-chat model {forbidden} must never be probed"
        );
    }

    let st = env.app.state.read().unwrap();
    let models = &st.providers["mistral"].keys[0].models;
    assert_eq!(models.len(), 4);
    for ok_id in ["mistral-small-latest", "ministral-8b-latest", "codestral-latest"] {
        let m = models.iter().find(|m| m.id == ok_id).expect("chat model present");
        assert_eq!(m.status, ModelProbeStatus::Ok, "{ok_id} should be green");
    }
    let medium = models
        .iter()
        .find(|m| m.id == "mistral-medium-latest")
        .expect("mistral-medium-latest present");
    assert_eq!(medium.status, ModelProbeStatus::Unavailable);
    assert_eq!(
        medium.status_label,
        "HTTP 402: Upgrade workspace to access mistral-medium-latest"
    );
    assert!(!medium.status_label.contains("No disponible en free tier"));

    drop(st);
    env.cleanup();
    h.abort();
}

// =============================================================================================
// Phase 6A: Reusable Packs (CRUD, slug validation, secret blocking, export/import, apply)
// =============================================================================================

fn sample_pack_payload(id: &str, name: &str) -> Value {
    json!({
        "schema_version": 1,
        "id": id,
        "name": name,
        "description": "Equipo reutilizable de desarrollo y revision.",
        "tags": ["rust", "review"],
        "team": {
            "orchestrator": {
                "provider": "google",
                "model": "gemini-2.5-pro",
                "thinking_effort": "high"
            },
            "workers": [
                {
                    "role": "coder",
                    "provider": "cerebras",
                    "model": "llama-3.3-70b",
                    "thinking_effort": "medium"
                }
            ],
            "permission_mode": "review"
        },
        "skills": ["rust-audit"],
        "mcp_servers": ["context7"]
    })
}

#[tokio::test]
async fn packs_crud_and_windows_safe_update_in_temp_dir() {
    let env = make_env("packs-crud", BTreeMap::new()).await;

    // Unauthenticated call must fail with 401.
    let unauth = env
        .client
        .get(format!("http://{}/api/v1/packs", env.addr))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // Create two packs out of alphabetical order.
    let (s1, v1) = env
        .post_json("/api/v1/packs", sample_pack_payload("zeta-pack", "Zeta Team"))
        .await;
    assert_eq!(s1, 200, "create zeta: {v1}");
    assert_eq!(v1["ok"], true);
    assert_eq!(v1["pack"]["schema_version"], 1);
    assert_eq!(v1["pack"]["id"], "zeta-pack");

    let (s2, v2) = env
        .post_json("/api/v1/packs", sample_pack_payload("alpha-pack", "Alpha Team"))
        .await;
    assert_eq!(s2, 200, "create alpha: {v2}");
    let initial_created_at = v2["pack"]["created_at"].as_str().unwrap().to_owned();

    // Verify exact path `<arccode_dir>/packs/<pack-id>.json`.
    let alpha_path = env.paths.packs_dir.join("alpha-pack.json");
    assert!(alpha_path.is_file(), "pack file must exist at {}", alpha_path.display());

    // List returns sorted summaries.
    let list = env.get_json("/api/v1/packs").await;
    let items = list["packs"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], "alpha-pack");
    assert_eq!(items[1]["id"], "zeta-pack");
    assert_eq!(items[0]["worker_count"], 1);

    // Update existing pack (exercises Windows-safe atomic overwrite of existing file).
    let mut updated_payload = sample_pack_payload("alpha-pack", "Alpha Team v2");
    updated_payload["description"] = json!("Descripcion actualizada en sitio.");
    updated_payload["team"]["permission_mode"] = json!("turbo");
    let (s_upd, v_upd) = env.post_json("/api/v1/packs", updated_payload).await;
    assert_eq!(s_upd, 200, "update alpha: {v_upd}");
    assert_eq!(v_upd["pack"]["name"], "Alpha Team v2");
    assert_eq!(v_upd["pack"]["team"]["permission_mode"], "turbo");
    assert_eq!(v_upd["pack"]["created_at"].as_str().unwrap(), initial_created_at);

    // Ensure no leftover `.tmp.*` files remain in packs_dir.
    let left_tmp = fs::read_dir(&env.paths.packs_dir)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().contains(".tmp."));
    assert!(!left_tmp, "atomic write must not leave temporary files behind");

    // GET single pack reflects updated data.
    let got = env.get_json("/api/v1/packs/alpha-pack").await;
    assert_eq!(got["pack"]["name"], "Alpha Team v2");
    assert_eq!(got["pack"]["description"], "Descripcion actualizada en sitio.");

    // DELETE pack and verify 404 afterward.
    let (s_del, _, v_del) = env
        .req(reqwest::Method::DELETE, "/api/v1/packs/alpha-pack", None, &[])
        .await;
    assert_eq!(s_del, 200);
    assert_eq!(v_del["removed"], true);
    assert!(!alpha_path.exists());

    let (s_missing, _, _) = env
        .req(reqwest::Method::GET, "/api/v1/packs/alpha-pack", None, &[])
        .await;
    assert_eq!(s_missing, 404);

    env.cleanup();
}

#[tokio::test]
async fn packs_reject_invalid_ids_and_path_traversal() {
    use crate::packs::validate_pack_id;

    let too_long = "a".repeat(65);
    let max_ok = "a".repeat(64);
    assert!(validate_pack_id(&max_ok).is_ok());
    assert!(validate_pack_id("team-review-1").is_ok());

    for bad in [
        "",
        "../x",
        "..\\x",
        "a/b",
        "a\\b",
        "import",
        "export",
        "apply",
        "con",
        "nul",
        "-leading",
        "trailing-",
        "UpperCase",
        "has space",
        too_long.as_str(),
    ] {
        assert!(validate_pack_id(bad).is_err(), "expected invalid id: {bad:?}");
    }

    let env = make_env("packs-invalid-id", BTreeMap::new()).await;

    for bad in ["../x", "a/b", "import", "export"] {
        let (status, body) = env
            .post_json("/api/v1/packs", sample_pack_payload(bad, "Bad ID Pack"))
            .await;
        assert_eq!(status, 400, "bad id {bad:?} must return 400: {body}");
        assert_eq!(body["error"]["code"], "invalid_pack_id");
    }

    let list = env.get_json("/api/v1/packs").await;
    assert_eq!(list["packs"].as_array().unwrap().len(), 0);

    env.cleanup();
}

#[tokio::test]
async fn packs_block_secrets_on_create_and_import_and_never_emit_key_id_on_export() {
    let env = make_env("packs-secrets", BTreeMap::new()).await;
    let registered_secret = "mistral-super-secret-vault-token-998877";
    env.app.redactor.register(registered_secret);

    // 1. Create with unredacted API key pattern in description -> HTTP 400.
    let mut bad_desc = sample_pack_payload("leak-desc", "Leak Desc");
    bad_desc["description"] = json!("Usa esta clave AIzaSyFakeSecretValue1234567890 para pruebas");
    let (s1, v1) = env.post_json("/api/v1/packs", bad_desc).await;
    assert_eq!(s1, 400, "secret in description must be blocked: {v1}");
    assert_eq!(v1["error"]["code"], "secret_detected");
    assert!(!v1.to_string().contains("AIzaSyFakeSecretValue"));

    // 2. Create with forbidden local `key_id` field -> HTTP 400.
    let mut with_key_id = sample_pack_payload("leak-keyid", "Leak KeyId");
    with_key_id["team"]["orchestrator"]["key_id"] = json!("k-12345678");
    let (s2, v2) = env.post_json("/api/v1/packs", with_key_id).await;
    assert_eq!(s2, 400, "key_id must be blocked: {v2}");
    assert_eq!(v2["error"]["code"], "secret_detected");

    // 3. Import with OpenRouter key in tags -> HTTP 400.
    let mut import_secret = sample_pack_payload("import-leak", "Import Leak");
    import_secret["tags"] = json!(["sk-or-v1-0123456789abcdef0123456789"]);
    let (s3, v3) = env.post_json("/api/v1/packs/import", import_secret).await;
    assert_eq!(s3, 400, "secret on import must be blocked: {v3}");
    assert_eq!(v3["error"]["code"], "secret_detected");

    // 4. Import with registered vault secret in skills -> HTTP 400.
    let mut import_registered = sample_pack_payload("import-reg", "Import Reg");
    import_registered["skills"] = json!([format!("skill-{registered_secret}")]);
    let (s4, v4) = env.post_json("/api/v1/packs/import", import_registered).await;
    assert_eq!(s4, 400, "registered secret on import must be blocked: {v4}");
    assert_eq!(v4["error"]["code"], "secret_detected");
    assert!(!v4.to_string().contains(registered_secret));

    // 5. Import with Bearer token -> HTTP 400.
    let mut import_bearer = sample_pack_payload("import-bearer", "Import Bearer");
    import_bearer["description"] = json!("Header: Bearer my-raw-secret-token-xyz");
    let (s5, v5) = env.post_json("/api/v1/packs/import", import_bearer).await;
    assert_eq!(s5, 400, "bearer token on import must be blocked: {v5}");
    assert_eq!(v5["error"]["code"], "secret_detected");

    // 6. Save clean pack, export it, assert zero `key_id` or secrets, and round-trip via import.
    let (s_ok, _) = env
        .post_json("/api/v1/packs", sample_pack_payload("clean-pack", "Clean Pack"))
        .await;
    assert_eq!(s_ok, 200);

    let (s_exp, _, exported) = env
        .req(reqwest::Method::GET, "/api/v1/packs/clean-pack/export", None, &[])
        .await;
    assert_eq!(s_exp, 200);
    let exported_str = serde_json::to_string(&exported).unwrap();
    assert_eq!(exported["schema_version"], 1);
    assert_eq!(exported["id"], "clean-pack");
    assert!(!exported_str.contains("key_id"), "export must never contain key_id: {exported_str}");
    assert!(!exported_str.contains(registered_secret));
    assert!(!dir_contains_string(&env.paths.packs_dir, "key_id"));
    assert!(!dir_contains_string(&env.paths.packs_dir, "AIzaSyFakeSecretValue"));

    // Round-trip import of exported JSON succeeds and reports missing local keys cleanly.
    let (s_imp, v_imp) = env.post_json("/api/v1/packs/import", exported).await;
    assert_eq!(s_imp, 200, "round-trip import failed: {v_imp}");
    assert_eq!(v_imp["ok"], true);
    assert_eq!(v_imp["pack"]["id"], "clean-pack");
    assert!(
        !v_imp["missing_requirements"].as_array().unwrap().is_empty(),
        "without local keys configured, import must report missing_requirements"
    );

    env.cleanup();
}

#[tokio::test]
async fn packs_apply_dry_run_and_commit_resolves_multiple_keys_and_reports_missing() {
    let env = make_env("packs-apply", BTreeMap::new()).await;

    // Configure 2 active Google keys and 1 active Cerebras key; leave Groq unconfigured.
    let g_key_1 = env.add_key("google", "AIzaSyGooglePackKeyOne1111111111").await;
    let g_key_2 = env.add_key("google", "AIzaSyGooglePackKeyTwo2222222222").await;
    let c_key_1 = env.add_key("cerebras", "csk-CerebrasPackKeyOne1111111111").await;

    env.set_models("google", &g_key_1, vec![pm("gemini-2.5-pro", Some(1_000_000), true)]);
    env.set_models("google", &g_key_2, vec![pm("gemini-2.5-pro", Some(1_000_000), true)]);
    env.set_models("cerebras", &c_key_1, vec![pm("llama-3.3-70b", Some(128_000), false)]);

    let pack_body = json!({
        "schema_version": 1,
        "id": "multi-team",
        "name": "Multi Team Pack",
        "description": "Orquestador Google + obreros Cerebras y Groq.",
        "tags": ["multi", "prod"],
        "team": {
            "orchestrator": {
                "provider": "google",
                "model": "gemini-2.5-pro",
                "thinking_effort": "high"
            },
            "workers": [
                {
                    "role": "coder",
                    "provider": "cerebras",
                    "model": "llama-3.3-70b",
                    "thinking_effort": "medium"
                },
                {
                    "role": "reviewer",
                    "provider": "cerebras",
                    "model": "qwen-missing",
                    "thinking_effort": "low"
                },
                {
                    "role": "fast-helper",
                    "provider": "groq",
                    "model": "llama-3.1-8b-instant",
                    "thinking_effort": "low"
                }
            ],
            "permission_mode": "auto"
        },
        "skills": ["code-review"],
        "mcp_servers": ["context7"]
    });
    let (s_create, v_create) = env.post_json("/api/v1/packs", pack_body).await;
    assert_eq!(s_create, 200, "create pack: {v_create}");

    // 1. Apply with default body `{}` -> `dry_run: true` by default, zero state mutation.
    let (s_dry, v_dry) = env.post_json("/api/v1/packs/multi-team/apply", json!({})).await;
    assert_eq!(s_dry, 200, "dry_run apply: {v_dry}");
    assert_eq!(v_dry["ok"], true);
    assert_eq!(v_dry["dry_run"], true);
    assert_eq!(v_dry["applied"], false);
    assert!(v_dry.get("orchestrator").is_none());

    // Picks FIRST valid key when multiple keys exist on Google.
    assert_eq!(v_dry["resolution"]["orchestrator"]["key_id"], g_key_1);
    assert_eq!(v_dry["resolution"]["orchestrator"]["available_keys"], 2);
    assert_eq!(v_dry["resolution"]["orchestrator"]["status"], "resolved");

    // Worker statuses: resolved, missing_model, missing_key.
    let workers_res = v_dry["resolution"]["workers"].as_array().unwrap();
    assert_eq!(workers_res.len(), 3);
    assert_eq!(workers_res[0]["key_id"], c_key_1);
    assert_eq!(workers_res[0]["status"], "resolved");
    assert_eq!(workers_res[1]["key_id"], c_key_1);
    assert_eq!(workers_res[1]["status"], "missing_model");
    assert!(workers_res[2].get("key_id").is_none());
    assert_eq!(workers_res[2]["status"], "missing_key");

    let missing = v_dry["missing_requirements"].as_array().unwrap();
    assert_eq!(missing.len(), 2);
    assert!(missing.iter().any(|m| m["kind"] == "missing_model" && m["model"] == "qwen-missing"));
    assert!(missing.iter().any(|m| m["kind"] == "missing_provider_key" && m["provider"] == "groq"));
    assert!(!v_dry["warnings"].as_array().unwrap().is_empty());

    // Dry run must NOT create any orchestrator in RouterState.
    assert!(env.app.state.read().unwrap().orchestrators.is_empty());

    // 2. Apply with `dry_run: false` -> creates OrchestratorConfig without touching API keys.
    let (s_apply, v_apply) = env
        .post_json("/api/v1/packs/multi-team/apply", json!({ "dry_run": false }))
        .await;
    assert_eq!(s_apply, 200, "real apply: {v_apply}");
    assert_eq!(v_apply["ok"], true);
    assert_eq!(v_apply["dry_run"], false);
    assert_eq!(v_apply["applied"], true);
    assert_eq!(v_apply["orchestrator"]["id"], "multi-team");
    assert_eq!(v_apply["orchestrator"]["name"], "Multi Team Pack");

    {
        let st = env.app.state.read().unwrap();
        assert_eq!(st.orchestrators.len(), 1);
        let orch = &st.orchestrators[0];
        assert_eq!(orch.id, "multi-team");
        assert_eq!(orch.thinking, Some(ThinkingLevel::High));
        assert_eq!(orch.orchestrators.len(), 1);
        assert_eq!(orch.orchestrators[0].provider, "google");
        assert_eq!(orch.orchestrators[0].model, "gemini-2.5-pro");
        assert_eq!(orch.orchestrators[0].key_id.as_deref(), Some(g_key_1.as_str()));
        assert_eq!(orch.workers.len(), 3);
        assert_eq!(orch.workers[0].key_id.as_deref(), Some(c_key_1.as_str()));
        assert!(orch.workers[2].key_id.is_none());

        // Existing API keys must remain completely untouched.
        assert_eq!(st.providers["google"].keys.len(), 2);
        assert_eq!(st.providers["google"].keys[0].key_id, g_key_1);
        assert_eq!(st.providers["google"].keys[1].key_id, g_key_2);
        assert_eq!(st.providers["cerebras"].keys.len(), 1);
        assert_eq!(st.providers["cerebras"].keys[0].key_id, c_key_1);
        assert!(!st.providers.contains_key("groq"));
    }

    // 3. Re-applying updates the same OrchestratorConfig in-place without duplicating.
    let mut renamed = sample_pack_payload("multi-team", "Multi Team Updated");
    renamed["team"]["permission_mode"] = json!("turbo");
    let (s_ren, _) = env.post_json("/api/v1/packs", renamed).await;
    assert_eq!(s_ren, 200);
    let (s_reapply, v_reapply) = env
        .post_json("/api/v1/packs/multi-team/apply", json!({ "dry_run": false }))
        .await;
    assert_eq!(s_reapply, 200);
    assert_eq!(v_reapply["orchestrator"]["name"], "Multi Team Updated");
    assert_eq!(env.app.state.read().unwrap().orchestrators.len(), 1);

    env.cleanup();
}

#[tokio::test]
async fn sandboxes_http_endpoints_enforce_auth_and_abort_merge_conflicts() {
    let env = make_env("sandboxes-http", BTreeMap::new()).await;

    // 1. Unauthenticated request must return HTTP 401.
    let unauth = env
        .client
        .get(format!("http://{}/api/v1/sandboxes", env.addr))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // Skip Git-backed portion cleanly if `git` is not installed in PATH.
    let git_ok = std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !git_ok {
        env.cleanup();
        return;
    }

    let repo_dir = std::env::temp_dir().join(format!(
        "arccode-http-sandbox-repo-{}",
        Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&repo_dir).unwrap();
    let repo_str = repo_dir.to_string_lossy().into_owned();

    let run_git_test = |dir: &str, args: &[&str]| {
        let mut cmd = std::process::Command::new("git");
        cmd.arg("-C").arg(dir).args(args);
        cmd.env("GIT_TERMINAL_PROMPT", "0");
        let out = cmd.output().expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_git_test(&repo_str, &["init"]);
    fs::write(repo_dir.join("app.txt"), "base line\n").unwrap();
    run_git_test(&repo_str, &["add", "app.txt"]);
    run_git_test(
        &repo_str,
        &[
            "-c",
            "user.name=ArcCodeTest",
            "-c",
            "user.email=test@arccode.local",
            "commit",
            "-m",
            "init",
        ],
    );

    // 2. Create sandbox via HTTP.
    let (s_create, v_create) = env
        .post_json(
            "/api/v1/sandboxes",
            json!({ "repo_path": repo_str, "name": "Conflict Test" }),
        )
        .await;
    assert_eq!(s_create, 200, "create sandbox: {v_create}");
    assert_eq!(v_create["ok"], true);
    assert_eq!(v_create["main_repo_dirty"], false);
    assert_eq!(v_create["isolation_capabilities"]["path_policy"], true);
    let sid = v_create["sandbox"]["id"].as_str().unwrap().to_owned();
    let wt_path = v_create["sandbox"]["worktree_path"].as_str().unwrap().to_owned();

    // 3. List sandboxes via HTTP.
    let list_val = env.get_json("/api/v1/sandboxes").await;
    assert_eq!(list_val["sandboxes"].as_array().unwrap().len(), 1);
    assert_eq!(list_val["sandboxes"][0]["id"], sid);
    assert_eq!(list_val["sandboxes"][0]["exists_on_disk"], true);

    // 4. Create conflicting commits on sandbox branch and main branch.
    fs::write(Path::new(&wt_path).join("app.txt"), "sandbox version\n").unwrap();
    run_git_test(&wt_path, &["add", "app.txt"]);
    run_git_test(
        &wt_path,
        &[
            "-c",
            "user.name=ArcCodeTest",
            "-c",
            "user.email=test@arccode.local",
            "commit",
            "-m",
            "sandbox edit",
        ],
    );

    fs::write(repo_dir.join("app.txt"), "main branch version\n").unwrap();
    run_git_test(&repo_str, &["add", "app.txt"]);
    run_git_test(
        &repo_str,
        &[
            "-c",
            "user.name=ArcCodeTest",
            "-c",
            "user.email=test@arccode.local",
            "commit",
            "-m",
            "main edit",
        ],
    );

    // 5. Diff endpoint reports ahead commit and diff text.
    let (s_diff, _, v_diff) = env
        .req(
            reqwest::Method::GET,
            &format!("/api/v1/sandboxes/{sid}/diff"),
            None,
            &[],
        )
        .await;
    assert_eq!(s_diff, 200, "diff: {v_diff}");
    assert_eq!(v_diff["ahead_commits"].as_array().unwrap().len(), 1);
    assert!(v_diff["diff"].as_str().unwrap().contains("sandbox version"));
    assert_eq!(v_diff["truncated"], false);

    // 6. Promote dry_run (default empty body) detects conflict without touching main repo.
    let (s_dry, v_dry) = env
        .post_json(&format!("/api/v1/sandboxes/{sid}/promote"), json!({}))
        .await;
    assert_eq!(s_dry, 200, "dry promote: {v_dry}");
    assert_eq!(v_dry["dry_run"], true);
    assert_eq!(v_dry["promoted"], false);
    assert_eq!(v_dry["can_merge_cleanly"], false);

    // 7. Real promote with conflict MUST return HTTP 409, report conflicted file, and abort merge cleanly.
    let (s_conf, v_conf) = env
        .post_json(
            &format!("/api/v1/sandboxes/{sid}/promote"),
            json!({ "dry_run": false, "confirm": true }),
        )
        .await;
    assert_eq!(s_conf, 409, "conflict promote must return 409: {v_conf}");
    assert_eq!(v_conf["error"]["code"], "merge_conflict");
    assert!(
        v_conf["error"]["conflicts"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|c| c == "app.txt")),
        "expected app.txt in conflicts: {v_conf}"
    );
    // Verify main repo was NOT left half-merged (MERGE_HEAD does not exist and app.txt intact).
    assert!(!repo_dir.join(".git").join("MERGE_HEAD").exists());
    assert_eq!(
        fs::read_to_string(repo_dir.join("app.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "main branch version\n"
    );

    // 8. Discard sandbox via HTTP with force=true&delete_branch=true.
    let (s_del, _, v_del) = env
        .req(
            reqwest::Method::DELETE,
            &format!("/api/v1/sandboxes/{sid}?force=true&delete_branch=true"),
            None,
            &[],
        )
        .await;
    assert_eq!(s_del, 200, "discard: {v_del}");
    assert_eq!(v_del["removed"], true);
    assert_eq!(v_del["branch_deleted"], true);
    assert!(!Path::new(&wt_path).exists());

    let _ = fs::remove_dir_all(&repo_dir);
    env.cleanup();
}

// =============================================================================================
// Phase 6D.2: HTTP Policy Check, Isolated Sandbox Exec, and Emergency Stop (/kill)
// =============================================================================================

fn git_cli_available() -> bool {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("--version");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.output().is_ok_and(|o| o.status.success())
}

fn run_git_in(dir: &str, args: &[&str]) {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_temp_git_repo(tag: &str) -> std::path::PathBuf {
    let repo_dir = std::env::temp_dir().join(format!(
        "arccode-http-6d2-{tag}-{}",
        Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&repo_dir).unwrap();
    let repo_str = repo_dir.to_string_lossy().into_owned();
    run_git_in(&repo_str, &["init"]);
    fs::write(repo_dir.join("app.txt"), "initial line\n").unwrap();
    run_git_in(&repo_str, &["add", "app.txt"]);
    run_git_in(
        &repo_str,
        &[
            "-c",
            "user.name=ArcCodeTest",
            "-c",
            "user.email=test@arccode.local",
            "commit",
            "-m",
            "init",
        ],
    );
    repo_dir
}

#[tokio::test]
async fn policy_check_http_enforces_auth_traversal_env_and_command_only_checks() {
    let env = make_env("policy-check-http", BTreeMap::new()).await;

    // 1. Unauthenticated call must return 401.
    let unauth = env
        .client
        .post(format!("http://{}/api/v1/policy/check", env.addr))
        .json(&json!({ "program": "git", "args": ["status"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Command-only check without sandbox_id/allowed_root succeeds (confirmed design).
    let (s_cmd, v_cmd) = env
        .post_json(
            "/api/v1/policy/check",
            json!({
                "program": "git",
                "args": ["status"],
                "permission_mode": "review"
            }),
        )
        .await;
    assert_eq!(s_cmd, 200, "command-only check: {v_cmd}");
    assert_eq!(v_cmd["ok"], true);
    assert!(v_cmd.get("path_decision").is_none());
    assert!(v_cmd["command_decision"].get("allow").is_some());
    assert_eq!(v_cmd["isolation_capabilities"]["command_policy"], true);

    // 3. Path-only check without root must return 400.
    let (s_noroot, v_noroot) = env
        .post_json("/api/v1/policy/check", json!({ "path": "app.txt" }))
        .await;
    assert_eq!(s_noroot, 400, "path without root must fail: {v_noroot}");
    assert_eq!(v_noroot["error"]["code"], "missing_allowed_root");

    // 4. Unknown sandbox_id must return 404.
    let (s_missing, v_missing) = env
        .post_json(
            "/api/v1/policy/check",
            json!({ "sandbox_id": "nonexistent-sb", "path": "app.txt" }),
        )
        .await;
    assert_eq!(s_missing, 404, "unknown sandbox_id must 404: {v_missing}");

    if !git_cli_available() {
        env.cleanup();
        return;
    }

    let repo_dir = init_temp_git_repo("policy");
    let repo_str = repo_dir.to_string_lossy().into_owned();
    let (s_create, v_create) = env
        .post_json(
            "/api/v1/sandboxes",
            json!({ "repo_path": repo_str, "name": "Policy Check SB" }),
        )
        .await;
    assert_eq!(s_create, 200, "create sandbox: {v_create}");
    let sid = v_create["sandbox"]["id"].as_str().unwrap().to_owned();

    // 5. Traversal `..` outside sandbox is denied.
    let (s_trav, v_trav) = env
        .post_json(
            "/api/v1/policy/check",
            json!({ "sandbox_id": sid, "path": "../outside.txt" }),
        )
        .await;
    assert_eq!(s_trav, 200, "traversal check: {v_trav}");
    assert!(
        v_trav["path_decision"].get("deny").is_some(),
        "traversal must be denied: {v_trav}"
    );

    // 6. `.env` inside sandbox is denied by hard denylist.
    let (s_env, v_env) = env
        .post_json(
            "/api/v1/policy/check",
            json!({ "sandbox_id": sid, "path": ".env.local" }),
        )
        .await;
    assert_eq!(s_env, 200, ".env check: {v_env}");
    assert_eq!(v_env["path_decision"]["deny"]["rule"], "denied_env_file");

    // 7. Valid existing file inside sandbox is approved + command in review mode evaluated.
    let (s_ok, v_ok) = env
        .post_json(
            "/api/v1/policy/check",
            json!({
                "sandbox_id": sid,
                "path": "app.txt",
                "program": "git",
                "args": ["commit", "-m", "demo"],
                "permission_mode": "review"
            }),
        )
        .await;
    assert_eq!(s_ok, 200, "valid path + cmd check: {v_ok}");
    assert!(
        v_ok["path_decision"]["allow"]["normalized_path"]
            .as_str()
            .is_some_and(|p| p.ends_with("/app.txt")),
        "expected allowed normalized_path ending in /app.txt: {v_ok}"
    );
    assert!(
        v_ok["command_decision"].get("require_approval").is_some(),
        "git commit in review mode must require approval: {v_ok}"
    );

    let (s_del, _, _) = env
        .req(
            reqwest::Method::DELETE,
            &format!("/api/v1/sandboxes/{sid}?force=true&delete_branch=true"),
            None,
            &[],
        )
        .await;
    assert_eq!(s_del, 200);
    let _ = fs::remove_dir_all(&repo_dir);
    env.cleanup();
}

#[tokio::test]
async fn sandbox_exec_http_enforces_auth_policy_redaction_and_64kib_truncation() {
    let env = make_env("sandbox-exec-http", BTreeMap::new()).await;

    // 1. Unauthenticated /exec and /kill must return 401.
    let unauth_exec = env
        .client
        .post(format!("http://{}/api/v1/sandboxes/sb-none/exec", env.addr))
        .json(&json!({ "program": "git", "args": ["status"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_exec.status(), StatusCode::UNAUTHORIZED);

    let unauth_kill = env
        .client
        .post(format!("http://{}/api/v1/sandboxes/sb-none/kill", env.addr))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_kill.status(), StatusCode::UNAUTHORIZED);

    if !git_cli_available() {
        env.cleanup();
        return;
    }

    let repo_dir = init_temp_git_repo("exec");
    let repo_str = repo_dir.to_string_lossy().into_owned();
    let (s_create, v_create) = env
        .post_json(
            "/api/v1/sandboxes",
            json!({ "repo_path": repo_str, "name": "Exec Test SB" }),
        )
        .await;
    assert_eq!(s_create, 200, "create sandbox: {v_create}");
    let sid = v_create["sandbox"]["id"].as_str().unwrap().to_owned();
    let wt_path = v_create["sandbox"]["worktree_path"].as_str().unwrap().to_owned();

    // Register a custom secret to verify redaction of captured stdout.
    let synthetic_secret = "csk-http-exec-secret-99887766";
    env.app.redactor.register(synthetic_secret);

    // 2. Denied command -> HTTP 403 (`command_denied`).
    let (s_deny, v_deny) = env
        .post_json(
            &format!("/api/v1/sandboxes/{sid}/exec"),
            json!({
                "program": "powershell",
                "args": ["-EncodedCommand", "QQ=="],
                "permission_mode": "turbo"
            }),
        )
        .await;
    assert_eq!(s_deny, 403, "denied command must return 403: {v_deny}");
    assert_eq!(v_deny["error"]["code"], "command_denied");

    // 3. Mutating command in review mode without `confirmed_approval: true` -> HTTP 409 (`approval_required`).
    let (s_appr, v_appr) = env
        .post_json(
            &format!("/api/v1/sandboxes/{sid}/exec"),
            json!({
                "program": "git",
                "args": ["commit", "-m", "should-require-approval"],
                "permission_mode": "review"
            }),
        )
        .await;
    assert_eq!(s_appr, 409, "unconfirmed approval must return 409: {v_appr}");
    assert_eq!(v_appr["error"]["code"], "approval_required");

    // 4. Commit a file with secrets and a >64 KiB file inside the sandbox worktree, then read via `git show`.
    fs::write(
        Path::new(&wt_path).join("secret-note.txt"),
        format!("vault={synthetic_secret} google=AIzaSyExecSecretLeak1234567890\n"),
    )
    .unwrap();
    let mut big_content = "A".repeat(65_534);
    big_content.push('🚀');
    big_content.push_str(&"B".repeat(5_000));
    fs::write(Path::new(&wt_path).join("big-output.txt"), &big_content).unwrap();
    run_git_in(&wt_path, &["add", "secret-note.txt", "big-output.txt"]);
    run_git_in(
        &wt_path,
        &[
            "-c",
            "user.name=ArcCodeTest",
            "-c",
            "user.email=test@arccode.local",
            "commit",
            "-m",
            "add test fixtures",
        ],
    );

    // Innocuous read-only command redacts secrets cleanly.
    let (s_exec, v_exec) = env
        .post_json(
            &format!("/api/v1/sandboxes/{sid}/exec"),
            json!({
                "program": "git",
                "args": ["show", "HEAD:secret-note.txt"],
                "permission_mode": "review",
                "timeout_secs": 15
            }),
        )
        .await;
    assert_eq!(s_exec, 200, "exec secret-note: {v_exec}");
    assert_eq!(v_exec["ok"], true);
    assert_eq!(v_exec["exit_code"], 0);
    assert_eq!(v_exec["timed_out"], false);
    assert_eq!(v_exec["killed"], false);
    assert_eq!(v_exec["stdout_truncated"], false);
    let out_text = v_exec["stdout"].as_str().unwrap();
    assert!(out_text.contains("[REDACTED]"), "expected redaction: {out_text}");
    assert!(!out_text.contains(synthetic_secret), "secret leaked: {out_text}");
    assert!(
        !out_text.contains("AIzaSyExecSecretLeak1234567890"),
        "pattern secret leaked: {out_text}"
    );

    // Output exceeding 64 KiB is truncated safely on a UTF-8 boundary.
    let (s_big, v_big) = env
        .post_json(
            &format!("/api/v1/sandboxes/{sid}/exec"),
            json!({
                "program": "git",
                "args": ["show", "HEAD:big-output.txt"],
                "permission_mode": "review"
            }),
        )
        .await;
    assert_eq!(s_big, 200, "exec big-output: {v_big}");
    assert_eq!(v_big["ok"], true);
    assert_eq!(v_big["exit_code"], 0);
    assert_eq!(v_big["stdout_truncated"], true);
    let big_stdout = v_big["stdout"].as_str().unwrap();
    assert!(big_stdout.len() <= 65_536);

    // 5. POST /kill with empty body and NO Content-Type header succeeds with signaled=0.
    let (s_kill, _, v_kill) = env
        .req(
            reqwest::Method::POST,
            &format!("/api/v1/sandboxes/{sid}/kill"),
            None,
            &[],
        )
        .await;
    assert_eq!(s_kill, 200, "empty-body kill without Content-Type: {v_kill}");
    assert_eq!(v_kill["ok"], true);
    assert_eq!(v_kill["sandbox_id"], sid);
    assert_eq!(v_kill["signaled"], 0);

    // 6. GET /api/v1/sandboxes includes `active_exec_ids` (empty after completion).
    let list_val = env.get_json("/api/v1/sandboxes").await;
    let item = list_val["sandboxes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == sid)
        .expect("sandbox in list");
    assert_eq!(item["active_exec_ids"], json!([]));

    let (s_del, _, _) = env
        .req(
            reqwest::Method::DELETE,
            &format!("/api/v1/sandboxes/{sid}?force=true&delete_branch=true"),
            None,
            &[],
        )
        .await;
    assert_eq!(s_del, 200);
    let _ = fs::remove_dir_all(&repo_dir);
    env.cleanup();
}

#[cfg(windows)]
#[tokio::test]
async fn sandbox_exec_and_kill_emergency_stop_terminates_ping_on_windows() {
    if !git_cli_available() {
        return;
    }

    let env = Arc::new(make_env("sandbox-kill-win", BTreeMap::new()).await);
    let repo_dir = init_temp_git_repo("kill-win");
    let repo_str = repo_dir.to_string_lossy().into_owned();

    let (s_create, v_create) = env
        .post_json(
            "/api/v1/sandboxes",
            json!({ "repo_path": repo_str, "name": "Emergency Stop Win" }),
        )
        .await;
    assert_eq!(s_create, 200, "create sandbox: {v_create}");
    let sid = v_create["sandbox"]["id"].as_str().unwrap().to_owned();

    let started = std::time::Instant::now();
    let exec_env = env.clone();
    let exec_sid = sid.clone();
    let exec_task = tokio::spawn(async move {
        exec_env
            .post_json(
                &format!("/api/v1/sandboxes/{exec_sid}/exec"),
                json!({
                    "program": "ping.exe",
                    "args": ["-n", "15", "127.0.0.1"],
                    "permission_mode": "review",
                    "timeout_secs": 30,
                    "confirmed_approval": true
                }),
            )
            .await
    });

    // Poll GET /api/v1/sandboxes until an active exec_id is registered (no timing race).
    let mut observed_exec_id: Option<String> = None;
    for _ in 0..100 {
        let list_val = env.get_json("/api/v1/sandboxes").await;
        if let Some(arr) = list_val["sandboxes"].as_array() {
            if let Some(item) = arr.iter().find(|s| s["id"] == sid) {
                if let Some(first) = item["active_exec_ids"]
                    .as_array()
                    .and_then(|ids| ids.first())
                    .and_then(Value::as_str)
                {
                    observed_exec_id = Some(first.to_owned());
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let active_exec_id = observed_exec_id
        .expect("expected active_exec_ids to expose running ping.exe before /kill");

    // Trigger Emergency Stop with empty body and NO Content-Type header.
    let (s_kill, _, v_kill) = env
        .req(
            reqwest::Method::POST,
            &format!("/api/v1/sandboxes/{sid}/kill"),
            None,
            &[],
        )
        .await;
    assert_eq!(s_kill, 200, "kill endpoint: {v_kill}");
    assert_eq!(v_kill["ok"], true);
    assert_eq!(v_kill["sandbox_id"], sid);
    assert!(
        v_kill["signaled"].as_u64().unwrap_or(0) >= 1,
        "expected at least 1 signaled execution: {v_kill}"
    );

    let (s_exec, v_exec) = exec_task.await.expect("exec task joined");
    assert_eq!(s_exec, 200, "exec response after kill: {v_exec}");
    assert_eq!(v_exec["ok"], true);
    assert_eq!(v_exec["exec_id"], active_exec_id);
    assert_eq!(v_exec["killed"], true);
    assert_eq!(v_exec["timed_out"], false);
    assert!(
        started.elapsed().as_secs() < 10,
        "Emergency Stop must terminate ping.exe immediately instead of waiting 15 pings"
    );

    // Active execution list must be empty again once RAII cleanup runs.
    let after_list = env.get_json("/api/v1/sandboxes").await;
    let item = after_list["sandboxes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == sid)
        .expect("sandbox still listed");
    assert_eq!(item["active_exec_ids"], json!([]));

    let (s_del, _, _) = env
        .req(
            reqwest::Method::DELETE,
            &format!("/api/v1/sandboxes/{sid}?force=true&delete_branch=true"),
            None,
            &[],
        )
        .await;
    assert_eq!(s_del, 200);

    let _ = fs::remove_dir_all(&repo_dir);
    let env = Arc::try_unwrap(env).ok().expect("single env owner");
    env.cleanup();
}

// =============================================================================================
// Stage 7A: Persistent Per-Project Memory HTTP Endpoints (/api/v1/memory/*)
// =============================================================================================

#[tokio::test]
async fn memory_http_endpoints_enforce_auth_validation_secret_blocking_crud_and_context_packing() {
    let env = make_env("memory-http-7a", BTreeMap::new()).await;

    // 1. All 6 endpoints must reject unauthenticated requests with 401.
    let unauth_cases: Vec<(reqwest::Method, &str, Option<Value>)> = vec![
        (reqwest::Method::GET, "/api/v1/memory/projects", None),
        (reqwest::Method::GET, "/api/v1/memory?repo_path=D:/Repos/MemDemo", None),
        (
            reqwest::Method::POST,
            "/api/v1/memory",
            Some(json!({
                "repo_path": "D:/Repos/MemDemo",
                "kind": "note",
                "title": "Sin auth",
                "content": "Debe fallar con 401"
            })),
        ),
        (
            reqwest::Method::PATCH,
            "/api/v1/memory/test-id",
            Some(json!({ "repo_path": "D:/Repos/MemDemo", "pinned": true })),
        ),
        (
            reqwest::Method::DELETE,
            "/api/v1/memory/test-id?repo_path=D:/Repos/MemDemo",
            None,
        ),
        (
            reqwest::Method::POST,
            "/api/v1/memory/context",
            Some(json!({ "repo_path": "D:/Repos/MemDemo" })),
        ),
    ];
    for (method, path, body) in unauth_cases {
        let mut rb = env.client.request(method.clone(), format!("http://{}{path}", env.addr));
        if let Some(b) = body {
            rb = rb.json(&b);
        }
        let res = rb.send().await.unwrap();
        assert_eq!(
            res.status(),
            StatusCode::UNAUTHORIZED,
            "expected 401 for {method} {path}"
        );
    }

    // 2. Omitting both `repo_path` and `project_hash` must return 400 (`missing_project_ref`).
    let (s_get_missing, _, v_get_missing) =
        env.req(reqwest::Method::GET, "/api/v1/memory", None, &[]).await;
    assert_eq!(s_get_missing, 400, "GET missing ref: {v_get_missing}");
    assert_eq!(v_get_missing["error"]["code"], "missing_project_ref");

    let (s_patch_missing, _, v_patch_missing) = env
        .req(
            reqwest::Method::PATCH,
            "/api/v1/memory/valid-id",
            Some(json!({ "pinned": true })),
            &[],
        )
        .await;
    assert_eq!(s_patch_missing, 400, "PATCH missing ref: {v_patch_missing}");
    assert_eq!(v_patch_missing["error"]["code"], "missing_project_ref");

    let (s_del_missing, _, v_del_missing) = env
        .req(reqwest::Method::DELETE, "/api/v1/memory/valid-id", None, &[])
        .await;
    assert_eq!(s_del_missing, 400, "DELETE missing ref: {v_del_missing}");
    assert_eq!(v_del_missing["error"]["code"], "missing_project_ref");

    let (s_ctx_missing, v_ctx_missing) = env.post_json("/api/v1/memory/context", json!({})).await;
    assert_eq!(s_ctx_missing, 400, "context missing ref: {v_ctx_missing}");
    assert_eq!(v_ctx_missing["error"]["code"], "missing_project_ref");

    // 3. Before any write: empty project list and empty entries array for a new repo.
    let init_projects = env.get_json("/api/v1/memory/projects").await;
    assert_eq!(init_projects["ok"], true);
    assert_eq!(init_projects["projects"], json!([]));

    let (s_empty, _, v_empty) = env
        .req(
            reqwest::Method::GET,
            "/api/v1/memory?repo_path=D%3A%5CRepos%5CMemDemo",
            None,
            &[],
        )
        .await;
    assert_eq!(s_empty, 200, "empty repo query: {v_empty}");
    assert_eq!(v_empty["ok"], true);
    assert_eq!(v_empty["entries"], json!([]));

    // 4. Secret blocking on POST returns 400 (`secret_detected`), does not echo secret, writes nothing.
    let leaked_key = "sk-proj-1234567890abcdef123456";
    let (s_sec, v_sec) = env
        .post_json(
            "/api/v1/memory",
            json!({
                "repo_path": r"D:\Repos\MemDemo",
                "kind": "fact",
                "title": "Clave filtrada",
                "content": format!("No guardar {leaked_key} en disco")
            }),
        )
        .await;
    assert_eq!(s_sec, 400, "secret must be blocked: {v_sec}");
    assert_eq!(v_sec["error"]["code"], "secret_detected");
    assert!(!v_sec.to_string().contains(leaked_key));
    assert_eq!(
        env.get_json("/api/v1/memory/projects").await["projects"],
        json!([])
    );

    // 5. Reserved route IDs (`projects`, `context`) are rejected; emoji-only title uses `mem-` fallback.
    for reserved in ["projects", "context"] {
        let (s_res, v_res) = env
            .post_json(
                "/api/v1/memory",
                json!({
                    "id": reserved,
                    "repo_path": r"D:\Repos\MemDemo",
                    "kind": "note",
                    "title": "Reservado",
                    "content": "No debe aceptarse"
                }),
            )
            .await;
        assert_eq!(s_res, 400, "reserved id '{reserved}' must 400: {v_res}");
        assert_eq!(v_res["error"]["code"], "invalid_memory_id");
    }

    let (s_fb, v_fb) = env
        .post_json(
            "/api/v1/memory",
            json!({
                "repo_path": r"D:\Repos\MemDemo\",
                "kind": "note",
                "title": "🚀✨!!!",
                "content": "Entrada con titulo solo simbolos para verificar slug de respaldo."
            }),
        )
        .await;
    assert_eq!(s_fb, 200, "fallback slug create: {v_fb}");
    let fallback_id = v_fb["entry"]["id"].as_str().unwrap().to_owned();
    assert!(fallback_id.starts_with("mem-"), "fallback_id={fallback_id}");
    let project_hash = v_fb["project_hash"].as_str().unwrap().to_owned();

    // 6. Full CRUD lifecycle + Windows path parity + duplicate id 409.
    let (s_c1, v_c1) = env
        .post_json(
            "/api/v1/memory",
            json!({
                "id": "arch-isolation",
                "repo_path": r"D:\Repos\MemDemo\",
                "kind": "decision",
                "title": "Aislamiento estricto en Windows",
                "content": "Usar git worktrees y Job Objects sin AppContainer.",
                "tags": ["Windows", "Security", "windows"],
                "pinned": true,
                "source": "grill_me"
            }),
        )
        .await;
    assert_eq!(s_c1, 200, "create pinned decision: {v_c1}");
    assert_eq!(v_c1["ok"], true);
    assert_eq!(v_c1["project_hash"], project_hash);
    assert_eq!(v_c1["entry"]["tags"], json!(["windows", "security"]));

    // Duplicate custom ID returns 409 conflict.
    let (s_dup, v_dup) = env
        .post_json(
            "/api/v1/memory",
            json!({
                "id": "arch-isolation",
                "repo_path": "d:/repos/memdemo",
                "kind": "decision",
                "title": "Duplicado",
                "content": "Debe fallar con 409"
            }),
        )
        .await;
    assert_eq!(s_dup, 409, "duplicate id must 409: {v_dup}");
    assert_eq!(v_dup["error"]["code"], "memory_id_conflict");

    // Create a large multibyte entry using forward-slash lowercase path variant (same project_hash).
    let (s_c2, v_c2) = env
        .post_json(
            "/api/v1/memory",
            json!({
                "id": "utf8-summary",
                "repo_path": "d:/repos/memdemo",
                "kind": "session_summary",
                "title": "Resumen multibyte 🚀",
                "content": "ñáéíóú🚀".repeat(120),
                "tags": ["multibyte"],
                "pinned": false,
                "source": "arccode"
            }),
        )
        .await;
    assert_eq!(s_c2, 200, "create multibyte summary: {v_c2}");
    assert_eq!(v_c2["project_hash"], project_hash);

    // GET /api/v1/memory/projects reports the single project with 3 entries, 1 pinned.
    let projs = env.get_json("/api/v1/memory/projects").await;
    assert_eq!(projs["ok"], true);
    let plist = projs["projects"].as_array().unwrap();
    assert_eq!(plist.len(), 1);
    assert_eq!(plist[0]["project_hash"], project_hash);
    assert_eq!(plist[0]["entry_count"], 3);
    assert_eq!(plist[0]["pinned_count"], 1);

    // GET /api/v1/memory with filters (`pinned=true`, `tag=windows`).
    let filtered = env
        .get_json(&format!(
            "/api/v1/memory?project_hash={project_hash}&pinned=true&tag=windows"
        ))
        .await;
    assert_eq!(filtered["ok"], true);
    let f_entries = filtered["entries"].as_array().unwrap();
    assert_eq!(f_entries.len(), 1);
    assert_eq!(f_entries[0]["id"], "arch-isolation");

    // PATCH updates fields cleanly, rejects secrets, and returns 404 on unknown ID.
    let (s_upd, _, v_upd) = env
        .req(
            reqwest::Method::PATCH,
            "/api/v1/memory/arch-isolation",
            Some(json!({
                "project_hash": project_hash,
                "title": "Aislamiento estricto actualizado",
                "tags": ["Windows", "Job Objects"]
            })),
            &[],
        )
        .await;
    assert_eq!(s_upd, 200, "patch entry: {v_upd}");
    assert_eq!(v_upd["ok"], true);
    assert_eq!(v_upd["entry"]["title"], "Aislamiento estricto actualizado");
    assert_eq!(v_upd["entry"]["tags"], json!(["windows", "job-objects"]));

    let (s_upd_sec, _, v_upd_sec) = env
        .req(
            reqwest::Method::PATCH,
            "/api/v1/memory/arch-isolation",
            Some(json!({
                "project_hash": project_hash,
                "content": format!("token={leaked_key}")
            })),
            &[],
        )
        .await;
    assert_eq!(s_upd_sec, 400, "patch secret blocked: {v_upd_sec}");
    assert_eq!(v_upd_sec["error"]["code"], "secret_detected");

    let (s_upd_404, _, _) = env
        .req(
            reqwest::Method::PATCH,
            "/api/v1/memory/does-not-exist",
            Some(json!({
                "project_hash": project_hash,
                "pinned": false
            })),
            &[],
        )
        .await;
    assert_eq!(s_upd_404, 404);

    // POST /api/v1/memory/context packs pinned first and respects `max_bytes` strictly on UTF-8 boundary.
    let (s_ctx, v_ctx) = env
        .post_json(
            "/api/v1/memory/context",
            json!({
                "project_hash": project_hash,
                "query": "multibyte",
                "max_bytes": 512
            }),
        )
        .await;
    assert_eq!(s_ctx, 200, "context pack: {v_ctx}");
    assert_eq!(v_ctx["ok"], true);
    assert_eq!(v_ctx["project_hash"], project_hash);
    assert_eq!(v_ctx["total_entries"], 3);
    assert_eq!(v_ctx["truncated"], true);
    let md = v_ctx["markdown"].as_str().unwrap();
    let bytes = v_ctx["bytes"].as_u64().unwrap() as usize;
    assert_eq!(bytes, md.len());
    assert!(bytes <= 512, "bytes={bytes} must be <= 512");
    let inc = v_ctx["included_ids"].as_array().unwrap();
    assert_eq!(inc[0], "arch-isolation");

    // DELETE unknown ID -> 404.
    let (s_del_404, _, _) = env
        .req(
            reqwest::Method::DELETE,
            &format!("/api/v1/memory/does-not-exist?project_hash={project_hash}"),
            None,
            &[],
        )
        .await;
    assert_eq!(s_del_404, 404);

    // DELETE all 3 entries -> 200 and project is omitted from GET /api/v1/memory/projects!
    for id in ["arch-isolation", "utf8-summary", fallback_id.as_str()] {
        let (s_del, _, v_del) = env
            .req(
                reqwest::Method::DELETE,
                &format!("/api/v1/memory/{id}?project_hash={project_hash}"),
                None,
                &[],
            )
            .await;
        assert_eq!(s_del, 200, "delete {id}: {v_del}");
        assert_eq!(v_del["ok"], true);
        assert_eq!(v_del["deleted"], true);
        assert_eq!(v_del["id"], id);
    }

    let after_projects = env.get_json("/api/v1/memory/projects").await;
    assert_eq!(after_projects["ok"], true);
    assert_eq!(
        after_projects["projects"],
        json!([]),
        "projects with 0 entries must be omitted from /api/v1/memory/projects"
    );

    env.cleanup();
}

// =============================================================================================
// Block 1 Hotfixes (BUG-03, BUG-04, BUG-05, BUG-09) & Stage 7B (/grill-me)
// =============================================================================================

#[tokio::test]
async fn bug03_sse_premature_cut_rotates_pre_commit_and_synthesizes_stop_post_commit() {
    use axum::body::Body;
    use bytes::Bytes;

    let mock_router = Router::new().route(
        "/or-chat",
        post(|Json(body): Json<Value>| async move {
            let model = body
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
            tokio::spawn(async move {
                match model.as_str() {
                    "broken-empty:free" => {
                        let _ = tx
                            .send(Ok(Bytes::from_static(
                                b": keepalive\n\ndata: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
                            )))
                            .await;
                        // Abrupt EOF with zero useful tokens and no finish_reason.
                    }
                    "broken-mid:free" => {
                        let _ = tx
                            .send(Ok(Bytes::from_static(
                                b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"pensando...\",\"content\":\"mitad\"}}]}\n\n",
                            )))
                            .await;
                        // Abrupt EOF mid-sentence without finish_reason or [DONE].
                    }
                    _ => {
                        let _ = tx
                            .send(Ok(Bytes::from_static(
                                b"data: {\"choices\":[{\"delta\":{\"content\":\"ok final\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                            )))
                            .await;
                    }
                }
            });
            axum::response::Response::builder()
                .status(StatusCode::OK)
                .header(axum::http::header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx)))
                .unwrap()
        }),
    );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "openrouter".to_owned(),
        ov(None, Some(format!("http://{up_addr}/or-chat"))),
    );
    let mut env = make_env("bug03-sse-cut", overrides).await;
    env.handles.push(up_handle);

    let key_id = env
        .add_key("openrouter", "sk-or-v1-bug03SingleKey1234567890")
        .await;
    env.set_models(
        "openrouter",
        &key_id,
        vec![
            pm("broken-empty:free", Some(131_072), true),
            pm("broken-mid:free", Some(131_072), true),
            pm("healthy:free", Some(131_072), true),
        ],
    );

    set_combo_core(
        &env.app,
        Some("cut-pre".into()),
        "Cut Pre",
        ComboRole::Worker,
        &[
            "openrouter/broken-empty:free".to_owned(),
            "openrouter/healthy:free".to_owned(),
        ],
        ThinkingLevel::Medium,
    )
    .unwrap();
    set_combo_core(
        &env.app,
        Some("cut-post".into()),
        "Cut Post",
        ComboRole::Worker,
        &[
            "openrouter/broken-mid:free".to_owned(),
            "openrouter/healthy:free".to_owned(),
        ],
        ThinkingLevel::Medium,
    )
    .unwrap();

    // Part A: premature EOF before useful content -> rotates automatically to healthy sibling model.
    let res_pre = env
        .client
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth(&env.token)
        .json(&json!({
            "model": "combo/cut-pre",
            "stream": true,
            "messages": [{ "role": "user", "content": "hola" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res_pre.status(), StatusCode::OK);
    assert_eq!(
        res_pre
            .headers()
            .get("x-arccode-model")
            .and_then(|v| v.to_str().ok()),
        Some("healthy:free")
    );
    assert_eq!(
        res_pre
            .headers()
            .get("x-arccode-model-fallbacks")
            .and_then(|v| v.to_str().ok()),
        Some("1")
    );
    let body_pre = res_pre.text().await.unwrap();
    assert!(body_pre.contains("ok final"), "body_pre={body_pre}");

    {
        let st = env.app.state.read().unwrap();
        let ck = crate::state::candidate_cooldown_key("openrouter", &key_id, "broken-empty:free");
        assert!(
            st.candidate_cooldowns.contains_key(&ck),
            "broken-empty must enter per-candidate cooldown"
        );
        assert_eq!(
            st.providers["openrouter"].keys[0].status,
            KeyStatus::Active,
            "sibling models on the same API key must remain active"
        );
    }

    // Part B: premature EOF AFTER emitting tokens -> emits single synthetic finish_reason + single [DONE]
    // and applies per-candidate cooldown so the next request rotates directly to healthy sibling.
    let res_post1 = env
        .client
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth(&env.token)
        .json(&json!({
            "model": "combo/cut-post",
            "stream": true,
            "messages": [{ "role": "user", "content": "hola" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res_post1.status(), StatusCode::OK);
    assert_eq!(
        res_post1
            .headers()
            .get("x-arccode-model")
            .and_then(|v| v.to_str().ok()),
        Some("broken-mid:free")
    );
    let body_post1 = res_post1.text().await.unwrap();
    assert!(body_post1.contains("mitad"), "body_post1={body_post1}");
    assert_eq!(
        body_post1.matches("\"finish_reason\":\"stop\"").count(),
        1,
        "must synthesize exactly one finish_reason=stop chunk: {body_post1}"
    );
    assert_eq!(
        body_post1.matches("data: [DONE]").count(),
        1,
        "must emit exactly one [DONE] marker: {body_post1}"
    );

    // Give spawned stream finalizer a moment to write candidate cooldown.
    tokio::time::sleep(Duration::from_millis(30)).await;
    {
        let st = env.app.state.read().unwrap();
        let ck = crate::state::candidate_cooldown_key("openrouter", &key_id, "broken-mid:free");
        assert!(
            st.candidate_cooldowns.contains_key(&ck),
            "broken-mid must enter per-candidate cooldown after post-token cut"
        );
    }

    // Next turn on the same combo must skip cooling broken-mid and hit healthy directly.
    let res_post2 = env
        .client
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth(&env.token)
        .json(&json!({
            "model": "combo/cut-post",
            "stream": true,
            "messages": [{ "role": "user", "content": "siguiente" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res_post2.status(), StatusCode::OK);
    assert_eq!(
        res_post2
            .headers()
            .get("x-arccode-model")
            .and_then(|v| v.to_str().ok()),
        Some("healthy:free")
    );
    assert_eq!(
        res_post2
            .headers()
            .get("x-arccode-rotated-count")
            .and_then(|v| v.to_str().ok()),
        Some("0")
    );

    env.cleanup();
}

#[tokio::test]
async fn bug04_timeout_puts_only_failed_model_in_cooldown_and_rotates_same_key() {
    let slow_hits = Arc::new(AtomicUsize::new(0));
    let slow_hits_clone = slow_hits.clone();

    let mock_router = Router::new().route(
        "/or-chat",
        post(move |Json(body): Json<Value>| {
            let hits = slow_hits_clone.clone();
            async move {
                let model = body.get("model").and_then(Value::as_str).unwrap_or("");
                if model == "slow-timeout:free" {
                    hits.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(650)).await;
                    (
                        StatusCode::OK,
                        Json(json!({ "choices": [{ "message": { "content": "too late" } }] })),
                    )
                } else {
                    (
                        StatusCode::OK,
                        Json(json!({
                            "choices": [{ "message": { "content": "fast ok" } }],
                            "usage": { "prompt_tokens": 12, "completion_tokens": 5 }
                        })),
                    )
                }
            }
        }),
    );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "openrouter".to_owned(),
        ov(None, Some(format!("http://{up_addr}/or-chat"))),
    );
    let mut env = make_env("bug04-timeout", overrides).await;
    env.handles.push(up_handle);
    env.app
        .set_revolver_timeouts(Duration::from_millis(180), Duration::from_millis(180));

    let key_id = env
        .add_key("openrouter", "sk-or-v1-bug04SingleKey1234567890")
        .await;
    env.set_models(
        "openrouter",
        &key_id,
        vec![
            pm("slow-timeout:free", Some(131_072), false),
            pm("fast-ok:free", Some(131_072), false),
        ],
    );
    set_combo_core(
        &env.app,
        Some("or-timeout".into()),
        "OR Timeout",
        ComboRole::Worker,
        &[
            "openrouter/slow-timeout:free".to_owned(),
            "openrouter/fast-ok:free".to_owned(),
        ],
        ThinkingLevel::Low,
    )
    .unwrap();

    // Call 1: slow-timeout exceeds 180ms -> enters per-candidate cooldown -> rotates to fast-ok on SAME key.
    let (s1, h1, v1) = env.chat("combo/or-timeout", &[], json!({})).await;
    assert_eq!(s1, 200, "first call failed: {v1}");
    assert_eq!(
        h1.get("x-arccode-model").and_then(|v| v.to_str().ok()),
        Some("fast-ok:free")
    );
    assert_eq!(
        h1.get("x-arccode-model-fallbacks")
            .and_then(|v| v.to_str().ok()),
        Some("1")
    );
    assert_eq!(slow_hits.load(Ordering::SeqCst), 1);

    {
        let st = env.app.state.read().unwrap();
        let ck = crate::state::candidate_cooldown_key("openrouter", &key_id, "slow-timeout:free");
        assert!(st.candidate_cooldowns.contains_key(&ck));
        assert_eq!(st.providers["openrouter"].keys[0].status, KeyStatus::Active);
    }

    // Call 2: skips cooling slow-timeout immediately without waiting another timeout.
    let (s2, h2, v2) = env.chat("combo/or-timeout", &[], json!({})).await;
    assert_eq!(s2, 200, "second call failed: {v2}");
    assert_eq!(
        h2.get("x-arccode-model").and_then(|v| v.to_str().ok()),
        Some("fast-ok:free")
    );
    assert_eq!(
        h2.get("x-arccode-rotated-count")
            .and_then(|v| v.to_str().ok()),
        Some("0")
    );
    assert_eq!(
        slow_hits.load(Ordering::SeqCst),
        1,
        "cooling model must not be re-hit on the second request"
    );

    env.cleanup();
}

#[tokio::test]
async fn bug05_concurrent_provider_refresh_never_clobbers_live_usage_or_context_window() {
    let mock_router = Router::new()
        .route(
            "/google-models",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(260)).await;
                Json(json!({
                    "data": [{ "id": "gemini-2.5-pro", "name": "Gemini 2.5 Pro" }]
                }))
            }),
        )
        .route(
            "/google-chat",
            post(|| async {
                Json(json!({
                    "choices": [{ "message": { "content": "from google" } }],
                    "usage": { "prompt_tokens": 100, "completion_tokens": 20 }
                }))
            }),
        )
        .route(
            "/or-chat",
            post(|| async {
                Json(json!({
                    "choices": [{ "message": { "content": "from openrouter" } }],
                    "usage": { "prompt_tokens": 55, "completion_tokens": 15 }
                }))
            }),
        );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "google".to_owned(),
        ov(
            Some(format!("http://{up_addr}/google-models")),
            Some(format!("http://{up_addr}/google-chat")),
        ),
    );
    overrides.insert(
        "openrouter".to_owned(),
        ov(None, Some(format!("http://{up_addr}/or-chat"))),
    );
    let mut env = make_env("bug05-usage-merge", overrides).await;
    env.handles.push(up_handle);

    let g_key = env
        .add_key("google", "AIzaSyBug05GoogleTestKey1234567890")
        .await;
    let or_key = env
        .add_key("openrouter", "sk-or-v1-Bug05OpenRouterKey123456")
        .await;
    env.set_models(
        "google",
        &g_key,
        vec![pm("gemini-2.5-pro", Some(1_000_000), true)],
    );
    env.set_models(
        "openrouter",
        &or_key,
        vec![pm("qwen-coder:free", Some(131_072), true)],
    );

    // Turn 1: Google (1M context) becomes last_provider.
    let (s1, _, v1) = env.chat("google/gemini-2.5-pro", &[], json!({})).await;
    assert_eq!(s1, 200, "google turn failed: {v1}");
    let u1 = env.get_json("/api/v1/usage").await;
    assert_eq!(u1["usage"]["last_provider"], "google");
    assert_eq!(u1["usage"]["last_context_window"], 1_000_000);

    // Concurrently start a slow Google catalog refresh (snapshots old `last_provider=google`)
    // AND execute a real OpenRouter turn (131_072 context) while the refresh is in-flight.
    let app_for_refresh = env.app.clone();
    let refresh_task = tokio::spawn(async move {
        refresh_provider_core(&app_for_refresh, "google", true)
            .await
            .expect("refresh google")
    });
    tokio::time::sleep(Duration::from_millis(40)).await;
    let (s2, _, v2) = env.chat("openrouter/qwen-coder:free", &[], json!({})).await;
    assert_eq!(s2, 200, "openrouter turn failed: {v2}");

    refresh_task.await.unwrap();

    // After the slow refresh finishes, live telemetry MUST still reflect OpenRouter + 131_072!
    let u2 = env.get_json("/api/v1/usage").await;
    assert_eq!(u2["usage"]["last_provider"], "openrouter");
    assert_eq!(u2["usage"]["last_model"], "qwen-coder:free");
    assert_eq!(u2["usage"]["last_key_id"], or_key);
    assert_eq!(u2["usage"]["last_context_window"], 131_072);
    assert!(u2["usage"]["last_updated_at_ms"].as_i64().unwrap_or(0) > 0);
    assert_eq!(u2["usage"]["total_requests"], 2);

    env.cleanup();
}

#[tokio::test]
async fn bug09_orchestrator_vs_worker_routes_audit_separation_and_solo_warning() {
    let mock_router = Router::new()
        .route(
            "/g-chat",
            post(|| async {
                Json(json!({
                    "choices": [{ "message": { "content": "plan" } }],
                    "usage": { "prompt_tokens": 40, "completion_tokens": 10 }
                }))
            }),
        )
        .route(
            "/c-chat",
            post(|| async {
                Json(json!({
                    "choices": [{ "message": { "content": "patch" } }],
                    "usage": { "prompt_tokens": 20, "completion_tokens": 30 }
                }))
            }),
        );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "google".to_owned(),
        ov(None, Some(format!("http://{up_addr}/g-chat"))),
    );
    overrides.insert(
        "cerebras".to_owned(),
        ov(None, Some(format!("http://{up_addr}/c-chat"))),
    );
    let mut env = make_env("bug09-orch-audit", overrides).await;
    env.handles.push(up_handle);

    let g_key = env
        .add_key("google", "AIzaSyBug09OrchGoogleKey1234567890")
        .await;
    let c_key = env
        .add_key("cerebras", "csk-Bug09WorkerCerebrasKey1234567")
        .await;
    env.set_models(
        "google",
        &g_key,
        vec![pm("gemini-2.5-pro", Some(1_000_000), true)],
    );
    env.set_models(
        "cerebras",
        &c_key,
        vec![pm("llama-3.3-70b", Some(128_000), false)],
    );

    let (s_orch, v_orch) = env
        .post_json(
            "/api/v1/orchestrators",
            json!({
                "id": "dev-team",
                "name": "Dev Team",
                "orchestrators": [{ "provider": "google", "model": "gemini-2.5-pro", "key_id": g_key }],
                "workers": [{ "provider": "cerebras", "model": "llama-3.3-70b", "key_id": c_key }],
                "allow_shared_key": false
            }),
        )
        .await;
    assert_eq!(s_orch, 200, "create orch: {v_orch}");
    assert_eq!(v_orch["orchestrator"]["orchestrator_route"], "orch/dev-team");
    assert_eq!(v_orch["orchestrator"]["worker_route"], "orch-worker/dev-team");
    assert_eq!(v_orch["orchestrator"]["worker_combos_available"], 1);
    assert_eq!(v_orch["orchestrator"]["solo_mode"], false);
    assert!(v_orch["orchestrator"]["warning"].is_null());

    // Execute 2 orchestrator turns and 1 worker turn under the same session.
    let (s_o1, _, _) = env
        .chat("orch/dev-team", &[("x-arccode-session", "s-bug09")], json!({}))
        .await;
    let (s_o2, _, _) = env
        .chat("orch/dev-team", &[("x-arccode-session", "s-bug09")], json!({}))
        .await;
    let (s_w1, _, _) = env
        .chat(
            "orch-worker/dev-team",
            &[("x-arccode-session", "s-bug09")],
            json!({}),
        )
        .await;
    assert_eq!((s_o1, s_o2, s_w1), (200, 200, 200));

    let audit = env.get_json("/api/v1/audit?session=s-bug09").await;
    assert_eq!(audit["totals"]["requests"], 3);
    assert_eq!(audit["totals"]["orchestrator_calls"], 2);
    assert_eq!(audit["totals"]["worker_calls"], 1);
    assert_eq!(audit["totals"]["worker_solo_calls"], 0);

    // Put the worker key into cooldown -> status reports solo_mode=true and readable warning.
    {
        let mut st = env.app.state.write().unwrap();
        let rec = &mut st.providers.get_mut("cerebras").unwrap().keys[0];
        rec.status = KeyStatus::Cooldown;
        rec.cooldown_until_ms = Some(chrono::Utc::now().timestamp_millis() + 60_000);
    }
    let status = env.get_json("/api/v1/orchestrators/dev-team/status").await;
    assert_eq!(status["orchestrator_route"], "orch/dev-team");
    assert_eq!(status["worker_route"], "orch-worker/dev-team");
    assert_eq!(status["worker_combos_available"], 0);
    assert_eq!(status["solo_mode"], true);
    assert!(
        status["warning"]
            .as_str()
            .is_some_and(|w| !w.trim().is_empty()),
        "expected non-empty solo mode warning: {status}"
    );

    env.cleanup();
}

#[tokio::test]
async fn grill_me_http_lifecycle_frozen_profile_secrets_and_memory_promotion() {
    let env = make_env("grill-http", BTreeMap::new()).await;

    // 1. All /api/v1/grill/* endpoints require Bearer authentication.
    let unauth_endpoints = [
        (reqwest::Method::GET, "/api/v1/grill/sessions"),
        (reqwest::Method::POST, "/api/v1/grill/sessions"),
        (reqwest::Method::GET, "/api/v1/grill/sessions/demo"),
        (reqwest::Method::POST, "/api/v1/grill/sessions/demo/turn"),
        (reqwest::Method::POST, "/api/v1/grill/sessions/demo/complete"),
        (
            reqwest::Method::POST,
            "/api/v1/grill/sessions/demo/prompt-pack",
        ),
    ];
    for (method, path) in unauth_endpoints {
        let res = env
            .client
            .request(method, format!("http://{}{path}", env.addr))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "path={path}");
    }

    // 2. Missing repo_path and project_hash -> 400 missing_project_ref.
    let (s_miss, _, v_miss) = env
        .req(reqwest::Method::GET, "/api/v1/grill/sessions", None, &[])
        .await;
    assert_eq!(s_miss, 400);
    assert_eq!(v_miss["error"]["code"], "missing_project_ref");

    let repo_win = r"D:\Repos\GrillDemo";
    let repo_alt = "d:/repos/grilldemo/";

    // 3. Secret in frozen_profile is blocked with 400 secret_detected.
    let (s_sec, v_sec) = env
        .post_json(
            "/api/v1/grill/sessions",
            json!({
                "repo_path": repo_win,
                "goal": "Definir flujo de entrevistas",
                "frozen_profile": ["No filtrar AIzaSyFakeGoogleSecretValue1234567890"]
            }),
        )
        .await;
    assert_eq!(s_sec, 400);
    assert_eq!(v_sec["error"]["code"], "secret_detected");

    // 4. Create clean session with immutable frozen_profile.
    let (s_create, v_create) = env
        .post_json(
            "/api/v1/grill/sessions",
            json!({
                "id": "arquitectura-7b",
                "repo_path": repo_win,
                "goal": "Diseñar motor /grill-me con memoria persistente 🚀",
                "mode": "strict",
                "frozen_profile": [
                    "Cero crates nuevos en Cargo.toml",
                    "Bloqueo estricto de secretos antes de persistir",
                    "Una sola pregunta abierta por turno"
                ]
            }),
        )
        .await;
    assert_eq!(s_create, 200, "create grill: {v_create}");
    assert_eq!(v_create["ok"], true);
    let project_hash = v_create["session"]["project_hash"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(v_create["session"]["id"], "arquitectura-7b");
    assert_eq!(v_create["session"]["mode"], "strict");
    assert_eq!(v_create["session"]["status"], "active");
    assert_eq!(
        v_create["session"]["frozen_profile"].as_array().unwrap().len(),
        3
    );

    // 5. GET list with Windows/POSIX variant path + GET single by project_hash.
    let list = env
        .get_json(&format!(
            "/api/v1/grill/sessions?repo_path={repo_alt}&status=active"
        ))
        .await;
    assert_eq!(list["ok"], true);
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1);
    let single = env
        .get_json(&format!(
            "/api/v1/grill/sessions/arquitectura-7b?project_hash={project_hash}"
        ))
        .await;
    assert_eq!(single["session"]["id"], "arquitectura-7b");

    // 6. Reject mutating frozen_profile and invalid question/answer combinations in /turn.
    let (s_imm, v_imm) = env
        .post_json(
            "/api/v1/grill/sessions/arquitectura-7b/turn",
            json!({
                "project_hash": project_hash,
                "question": "P1",
                "frozen_profile": ["intento de cambio"]
            }),
        )
        .await;
    assert_eq!(s_imm, 400);
    assert_eq!(v_imm["error"]["code"], "frozen_profile_immutable");

    let (s_both, v_both) = env
        .post_json(
            "/api/v1/grill/sessions/arquitectura-7b/turn",
            json!({
                "project_hash": project_hash,
                "question": "P1",
                "answer": "R1"
            }),
        )
        .await;
    assert_eq!(s_both, 400);
    assert_eq!(v_both["error"]["code"], "invalid_turn");

    let (s_none, v_none) = env
        .post_json(
            "/api/v1/grill/sessions/arquitectura-7b/turn",
            json!({ "project_hash": project_hash }),
        )
        .await;
    assert_eq!(s_none, 400);
    assert_eq!(v_none["error"]["code"], "invalid_turn");

    // 7. Ask Q1, reject Q2 (409 pending_question), reject secret in answer, then answer Q1 cleanly.
    let (s_q1, v_q1) = env
        .post_json(
            "/api/v1/grill/sessions/arquitectura-7b/turn",
            json!({
                "project_hash": project_hash,
                "question": "¿Cuándo queda congelado frozen_profile?",
                "recommended_option": "Inmutable al crear la sesión"
            }),
        )
        .await;
    assert_eq!(s_q1, 200, "ask q1: {v_q1}");
    assert_eq!(v_q1["session"]["qa_log"].as_array().unwrap().len(), 1);

    let (s_q2, v_q2) = env
        .post_json(
            "/api/v1/grill/sessions/arquitectura-7b/turn",
            json!({
                "project_hash": project_hash,
                "question": "¿Segunda pregunta simultánea?"
            }),
        )
        .await;
    assert_eq!(s_q2, 409);
    assert_eq!(v_q2["error"]["code"], "pending_question");

    let (s_asec, v_asec) = env
        .post_json(
            "/api/v1/grill/sessions/arquitectura-7b/turn",
            json!({
                "project_hash": project_hash,
                "answer": "Usar clave sk-1234567890abcdefghijklmnop"
            }),
        )
        .await;
    assert_eq!(s_asec, 400);
    assert_eq!(v_asec["error"]["code"], "secret_detected");

    let (s_a1, v_a1) = env
        .post_json(
            "/api/v1/grill/sessions/arquitectura-7b/turn",
            json!({
                "project_hash": project_hash,
                "answer": "Inmutable desde la creación, validado con 400 en /turn."
            }),
        )
        .await;
    assert_eq!(s_a1, 200, "answer q1: {v_a1}");
    assert_eq!(
        v_a1["session"]["qa_log"][0]["answer"],
        "Inmutable desde la creación, validado con 400 en /turn."
    );

    // 8. Prompt-pack respects max_bytes strictly on multibyte UTF-8 boundary.
    let (s_pack, v_pack) = env
        .post_json(
            "/api/v1/grill/sessions/arquitectura-7b/prompt-pack",
            json!({
                "project_hash": project_hash,
                "max_bytes": 512
            }),
        )
        .await;
    assert_eq!(s_pack, 200, "prompt-pack: {v_pack}");
    assert_eq!(v_pack["ok"], true);
    let md = v_pack["markdown"].as_str().unwrap();
    let bytes = v_pack["bytes"].as_u64().unwrap() as usize;
    assert_eq!(bytes, md.len());
    assert!(bytes <= 512);
    assert!(md.contains("Reglas congeladas"));

    // 9. /complete blocks secret in summary BEFORE persisting or promoting.
    let (s_csec, v_csec) = env
        .post_json(
            "/api/v1/grill/sessions/arquitectura-7b/complete",
            json!({
                "project_hash": project_hash,
                "summary": "Resumen con sk-1234567890abcdefghijklmnop",
                "promote_to_memory": true
            }),
        )
        .await;
    assert_eq!(s_csec, 400);
    assert_eq!(v_csec["error"]["code"], "secret_detected");

    // 10. Complete cleanly with promote_to_memory: true -> creates entry in memory.rs (source == "grill_me").
    let (s_done, v_done) = env
        .post_json(
            "/api/v1/grill/sessions/arquitectura-7b/complete",
            json!({
                "project_hash": project_hash,
                "summary": "Se aprobó el perfil congelado inmutable y bloqueo estricto de secretos.",
                "promote_to_memory": true,
                "memory_kind": "decision",
                "memory_tags": ["stage-7b"],
                "memory_pinned": true
            }),
        )
        .await;
    assert_eq!(s_done, 200, "complete grill: {v_done}");
    assert_eq!(v_done["ok"], true);
    assert_eq!(v_done["session"]["status"], "completed");
    let promoted = v_done["promoted_memory_ids"].as_array().unwrap();
    assert_eq!(promoted.len(), 1);
    let promoted_id = promoted[0].as_str().unwrap().to_owned();

    // Verify promoted memory entry is visible via Stage 7A GET /api/v1/memory.
    let mem = env
        .get_json(&format!("/api/v1/memory?project_hash={project_hash}"))
        .await;
    assert_eq!(mem["ok"], true);
    let entries = mem["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["id"], promoted_id);
    assert_eq!(entries[0]["source"], "grill_me");
    assert_eq!(entries[0]["kind"], "decision");
    assert_eq!(entries[0]["pinned"], true);

    // 11. Completing again returns 409 already_closed.
    let (s_again, v_again) = env
        .post_json(
            "/api/v1/grill/sessions/arquitectura-7b/complete",
            json!({ "project_hash": project_hash }),
        )
        .await;
    assert_eq!(s_again, 409);
    assert_eq!(v_again["error"]["code"], "already_closed");

    env.cleanup();
}

#[tokio::test]
async fn revolver_sanitizes_unicode_replacement_chars_in_outbound_payload() {
    // Unit check: string content + multimodal text parts sanitized; image_url untouched.
    let mut unit_payload = json!({
        "messages": [
            { "role": "user", "content": "salida CP850: espa\u{FFFD}a\u{FFFD}ok" },
            {
                "role": "user",
                "content": [
                    { "type": "text", "text": "parte\u{FFFD}dos" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAA" } }
                ]
            }
        ]
    });
    crate::revolver::sanitize_replacement_chars(&mut unit_payload);
    assert_eq!(unit_payload["messages"][0]["content"], "salida CP850: espa a ok");
    assert_eq!(unit_payload["messages"][1]["content"][0]["text"], "parte dos");
    assert_eq!(
        unit_payload["messages"][1]["content"][1]["image_url"]["url"],
        "data:image/png;base64,AAA"
    );

    // End-to-end check: upstream receives outbound payload with zero U+FFFD characters.
    let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let cap_clone = captured.clone();
    let mock_router = Router::new().route(
        "/nim-chat",
        post(move |Json(body): Json<Value>| {
            let cap = cap_clone.clone();
            async move {
                *cap.lock().unwrap() = Some(body);
                Json(json!({
                    "choices": [{ "message": { "content": "ok" } }],
                    "usage": { "prompt_tokens": 10, "completion_tokens": 2 }
                }))
            }
        }),
    );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "nvidia-nim".to_owned(),
        ov(None, Some(format!("http://{up_addr}/nim-chat"))),
    );
    let mut env = make_env("sanitize-ufffd", overrides).await;
    env.handles.push(up_handle);

    let key_id = env
        .add_key("nvidia-nim", "nvapi-TestSanitizeKey1234567890abcd")
        .await;
    env.set_models("nvidia-nim", &key_id, vec![pm("nim-model", Some(128_000), false)]);

    let (status, _, resp) = env
        .chat(
            "nvidia-nim/nim-model",
            &[],
            json!({
                "messages": [
                    { "role": "tool", "content": "C:\\Users\\Jos\u{FFFD}\\proyecto\u{FFFD}listo" },
                    { "role": "user", "content": [{ "type": "text", "text": "revisa\u{FFFD}esto" }] }
                ]
            }),
        )
        .await;
    assert_eq!(status, 200, "unexpected error: {resp}");

    let sent = captured.lock().unwrap().clone().expect("upstream called");
    let sent_str = serde_json::to_string(&sent).unwrap();
    assert!(!sent_str.contains('\u{FFFD}'), "outbound payload still had U+FFFD: {sent_str}");
    assert_eq!(sent["messages"][0]["content"], "C:\\Users\\Jos \\proyecto listo");
    assert_eq!(sent["messages"][1]["content"][0]["text"], "revisa esto");

    env.cleanup();
}

#[tokio::test]
async fn revolver_422_content_safety_skips_same_provider_without_cooldown_and_routes_to_next_provider() {
    let nim_models_hit: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let nim_hits_clone = nim_models_hit.clone();
    let google_hits = Arc::new(AtomicUsize::new(0));
    let google_hits_clone = google_hits.clone();

    let mock_router = Router::new()
        .route(
            "/nim-chat",
            post(move |Json(body): Json<Value>| {
                let hits = nim_hits_clone.clone();
                async move {
                    let model = body
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    hits.lock().unwrap().push(model);
                    (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        Json(json!({
                            "error": { "message": "input rejected by content safety screening" }
                        })),
                    )
                }
            }),
        )
        .route(
            "/google-chat",
            post(move || {
                let hits = google_hits_clone.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::OK,
                        Json(json!({
                            "choices": [{ "message": { "content": "handled by google" } }],
                            "usage": { "prompt_tokens": 15, "completion_tokens": 6 }
                        })),
                    )
                }
            }),
        );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "nvidia-nim".to_owned(),
        ov(None, Some(format!("http://{up_addr}/nim-chat"))),
    );
    overrides.insert(
        "google".to_owned(),
        ov(None, Some(format!("http://{up_addr}/google-chat"))),
    );
    let mut env = make_env("safety-422-skip", overrides).await;
    env.handles.push(up_handle);

    let nim_key = env
        .add_key("nvidia-nim", "nvapi-TestSafetySkipKey1234567890ab")
        .await;
    let g_key = env
        .add_key("google", "AIzaSyTestSafetyFallbackGoogle123456")
        .await;
    env.set_models(
        "nvidia-nim",
        &nim_key,
        vec![
            pm("nim-model-a", Some(128_000), false),
            pm("nim-model-b", Some(128_000), false),
        ],
    );
    env.set_models(
        "google",
        &g_key,
        vec![pm("gemini-2.5-pro", Some(1_000_000), true)],
    );

    set_combo_core(
        &env.app,
        Some("safety-fallback".into()),
        "Safety Fallback",
        ComboRole::Worker,
        &[
            "nvidia-nim/nim-model-a".to_owned(),
            "nvidia-nim/nim-model-b".to_owned(),
            "google/gemini-2.5-pro".to_owned(),
        ],
        ThinkingLevel::Low,
    )
    .unwrap();

    let (status, headers, body) = env.chat("combo/safety-fallback", &[], json!({})).await;
    assert_eq!(status, 200, "expected google fallback to succeed: {body}");
    assert_eq!(
        headers.get("x-arccode-provider").and_then(|v| v.to_str().ok()),
        Some("google")
    );
    assert_eq!(
        headers.get("x-arccode-model").and_then(|v| v.to_str().ok()),
        Some("gemini-2.5-pro")
    );
    assert_eq!(
        *nim_models_hit.lock().unwrap(),
        vec!["nim-model-a".to_owned()],
        "must skip remaining models of the same provider (nim-model-b) after 422"
    );
    assert_eq!(google_hits.load(Ordering::SeqCst), 1);

    // Key and candidate must NOT enter cooldown on deterministic HTTP 422 rejection.
    {
        let st = env.app.state.read().unwrap();
        let nim_rec = &st.providers["nvidia-nim"].keys[0];
        assert_eq!(nim_rec.status, KeyStatus::Active);
        assert!(nim_rec.cooldown_until_ms.is_none());
        assert!(
            st.candidate_cooldowns.is_empty(),
            "422 content safety must not add candidate cooldowns"
        );
    }

    env.cleanup();
}

#[tokio::test]
async fn revolver_returns_http_422_when_all_candidates_fail_content_safety() {
    let mock_router = Router::new()
        .route(
            "/nim-chat",
            post(|| async {
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({
                        "error": { "message": "input rejected by content safety screening" }
                    })),
                )
            }),
        )
        .route(
            "/google-chat",
            post(|| async {
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({
                        "error": { "message": "input rejected by content safety screening" }
                    })),
                )
            }),
        );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "nvidia-nim".to_owned(),
        ov(None, Some(format!("http://{up_addr}/nim-chat"))),
    );
    overrides.insert(
        "google".to_owned(),
        ov(None, Some(format!("http://{up_addr}/google-chat"))),
    );
    let mut env = make_env("safety-all-422", overrides).await;
    env.handles.push(up_handle);

    let nim_key = env
        .add_key("nvidia-nim", "nvapi-TestAll422NimKey1234567890abc")
        .await;
    let g_key = env
        .add_key("google", "AIzaSyTestAll422GoogleKey1234567890")
        .await;
    env.set_models("nvidia-nim", &nim_key, vec![pm("nim-model-a", Some(128_000), false)]);
    env.set_models("google", &g_key, vec![pm("gemini-2.5-pro", Some(1_000_000), true)]);

    set_combo_core(
        &env.app,
        Some("safety-all-fail".into()),
        "Safety All Fail",
        ComboRole::Worker,
        &[
            "nvidia-nim/nim-model-a".to_owned(),
            "google/gemini-2.5-pro".to_owned(),
        ],
        ThinkingLevel::Low,
    )
    .unwrap();

    let (status, _, body) = env.chat("combo/safety-all-fail", &[], json!({})).await;
    assert_eq!(status, 422, "must return HTTP 422 to stop TUI auto-retry loop: {body}");
    assert_eq!(body["error"]["code"], "content_safety_rejected");
    assert_eq!(body["error"]["retryable"], false);

    {
        let st = env.app.state.read().unwrap();
        assert_eq!(st.providers["nvidia-nim"].keys[0].status, KeyStatus::Active);
        assert_eq!(st.providers["google"].keys[0].status, KeyStatus::Active);
        assert!(st.candidate_cooldowns.is_empty());
    }

    env.cleanup();
}

#[tokio::test]
async fn fast_prober_sync_budget_defers_slow_models_and_discards_late_merge_after_key_delete() {
    let mock_router = Router::new()
        .route(
            "/models",
            get(|| async {
                Json(json!({
                    "data": [
                        { "id": "fast-a" },
                        { "id": "fast-b" },
                        { "id": "slow-a" },
                        { "id": "slow-b" }
                    ]
                }))
            }),
        )
        .route(
            "/chat",
            post(|Json(body): Json<Value>| async move {
                let model = body.get("model").and_then(Value::as_str).unwrap_or("");
                if model.starts_with("slow-") {
                    tokio::time::sleep(Duration::from_millis(900)).await;
                } else {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "choices": [{ "message": { "content": "ok" } }] })),
                )
            }),
        );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "groq".to_owned(),
        ov(
            Some(format!("http://{up_addr}/models")),
            Some(format!("http://{up_addr}/chat")),
        ),
    );
    let mut env = make_env("fast-prober-bg", overrides).await;
    env.handles.push(up_handle);
    env.app.set_sync_probe_budget(Some(Duration::from_millis(250)));

    // Key 1: add_key returns quickly within sync budget and defers the 2 slow models to background.
    let started = std::time::Instant::now();
    let (status, body) = env
        .post_json(
            "/api/v1/providers/groq/keys",
            json!({ "api_key": "gsk_FastProberKeyOne1234567890abcd", "label": "1ra API" }),
        )
        .await;
    let elapsed = started.elapsed();
    assert_eq!(status, 200, "add_key failed: {body}");
    assert!(
        elapsed < Duration::from_millis(900),
        "add_key blocked too long: {elapsed:?}"
    );
    assert_eq!(body["probing_in_background"], true);
    assert_eq!(body["probing_remaining"], 2);
    let key1 = body["key_id"].as_str().unwrap().to_owned();

    {
        let st = env.app.state.read().unwrap();
        let rec = &st.providers["groq"].keys[0];
        assert_eq!(rec.models.len(), 2);
        assert!(rec.models.iter().all(|m| m.status.is_green()));
    }

    // Delete key 1 BEFORE background probes finish; late results must be discarded cleanly.
    let (del_status, _, _) = env
        .req(
            reqwest::Method::DELETE,
            &format!("/api/v1/providers/groq/keys/{key1}"),
            None,
            &[],
        )
        .await;
    assert_eq!(del_status, 200);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    {
        let st = env.app.state.read().unwrap();
        assert!(
            st.providers["groq"].keys.is_empty(),
            "late background probe must NOT reinsert deleted key"
        );
    }

    // Key 2: keep alive and confirm background merge eventually populates all 4 green models.
    let (status2, body2) = env
        .post_json(
            "/api/v1/providers/groq/keys",
            json!({ "api_key": "gsk_FastProberKeyTwo1234567890efgh", "label": "2da API" }),
        )
        .await;
    assert_eq!(status2, 200, "add_key 2 failed: {body2}");
    assert_eq!(body2["probing_in_background"], true);
    assert_eq!(body2["probing_remaining"], 2);

    // Poll up to 2.5s for background probes to merge all 4 green models.
    let mut merged_all = false;
    for _ in 0..25 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let st = env.app.state.read().unwrap();
        if let Some(rec) = st.providers["groq"].keys.first()
            && rec.models.len() == 4
            && rec.models.iter().all(|m| m.status.is_green())
        {
            merged_all = true;
            break;
        }
    }
    assert!(merged_all, "background probe should merge slow models into state");

    env.cleanup();
}

#[tokio::test]
async fn prober_separates_model_quota_zero_from_daily_quota_exhausted_with_clean_error() {
    let or_hits = Arc::new(AtomicUsize::new(0));
    let or_hits_clone = or_hits.clone();

    let mock_router = Router::new()
        .route(
            "/g-models",
            get(|| async {
                Json(json!({
                    "models": [
                        { "name": "models/gemini-zero", "displayName": "Gemini Zero", "supportedGenerationMethods": ["generateContent"] },
                        { "name": "models/gemini-ok", "displayName": "Gemini OK", "supportedGenerationMethods": ["generateContent"] }
                    ]
                }))
            }),
        )
        .route(
            "/g-chat",
            post(|Json(body): Json<Value>| async move {
                let model = body.get("model").and_then(Value::as_str).unwrap_or("");
                if model == "gemini-zero" {
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        Json(json!([{
                            "error": {
                                "code": 429,
                                "message": "You exceeded your current quota, limit: 0 for this model.\nPlease check your plan.",
                                "details": [{ "quotaValue": "0" }]
                            }
                        }])),
                    )
                } else {
                    (
                        StatusCode::OK,
                        Json(json!({ "choices": [{ "message": { "content": "ok" } }] })),
                    )
                }
            }),
        )
        .route(
            "/or-models",
            get(|| async {
                Json(json!({
                    "data": [
                        { "id": "openrouter/m1:free", "name": "M1" },
                        { "id": "openrouter/m2:free", "name": "M2" },
                        { "id": "openrouter/m3:free", "name": "M3" }
                    ]
                }))
            }),
        )
        .route(
            "/or-chat",
            post(move || {
                let hits = or_hits_clone.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        Json(json!({
                            "error": {
                                "code": 429,
                                "message": "Rate limit exceeded: free-models-per-day.\nAdd 10 credits to unlock 1000 free model requests per day"
                            }
                        })),
                    )
                }
            }),
        );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "google".to_owned(),
        ov(
            Some(format!("http://{up_addr}/g-models")),
            Some(format!("http://{up_addr}/g-chat")),
        ),
    );
    overrides.insert(
        "openrouter".to_owned(),
        ov(
            Some(format!("http://{up_addr}/or-models")),
            Some(format!("http://{up_addr}/or-chat")),
        ),
    );
    let mut env = make_env("prober-quota-split", overrides).await;
    env.handles.push(up_handle);

    // Part A: Google ModelQuotaZero (`limit: 0`) marks ONLY gemini-zero Unavailable, probes gemini-ok,
    // and keeps the API key Active.
    let g_key = env
        .add_key("google", "AIzaSyProberModelQuotaZeroTest123456")
        .await;
    refresh_provider_core(&env.app, "google", false)
        .await
        .expect("google refresh");
    {
        let st = env.app.state.read().unwrap();
        let rec = st.providers["google"]
            .keys
            .iter()
            .find(|k| k.key_id == g_key)
            .unwrap();
        assert_eq!(rec.status, KeyStatus::Active, "limit: 0 must NOT cool down the key");
        assert!(rec.cooldown_until_ms.is_none());
        let zero = rec.models.iter().find(|m| m.id == "gemini-zero").unwrap();
        let ok = rec.models.iter().find(|m| m.id == "gemini-ok").unwrap();
        assert_eq!(zero.status, ModelProbeStatus::Unavailable);
        assert_eq!(ok.status, ModelProbeStatus::Ok);
    }

    // Part B: OpenRouter DailyQuotaExhausted (`free-models-per-day`) aborts immediately after 1st probe,
    // puts the key in long Cooldown, and saves a clean 1-line last_error.
    let or_key = env
        .add_key("openrouter", "sk-or-v1-ProberDailyQuotaExhausted12345")
        .await;
    refresh_provider_core(&env.app, "openrouter", false)
        .await
        .expect("openrouter refresh");
    assert_eq!(
        or_hits.load(Ordering::SeqCst),
        1,
        "daily quota exhaustion must abort remaining probes immediately after the first model"
    );
    {
        let st = env.app.state.read().unwrap();
        let rec = st.providers["openrouter"]
            .keys
            .iter()
            .find(|k| k.key_id == or_key)
            .unwrap();
        assert_eq!(rec.status, KeyStatus::Cooldown);
        assert!(rec.cooldown_until_ms.is_some());
        let err = rec.last_error.as_deref().expect("clean last_error");
        assert!(err.starts_with("HTTP 429:"));
        assert!(!err.contains('\n') && !err.contains('{') && !err.contains('['));
        assert!(err.len() <= 140);
    }

    env.cleanup();
}

#[test]
fn expanded_non_chat_filter_excludes_lyria_computer_use_antigravity_gliner_starcoder2_ising() {
    let excluded = [
        "google/lyria-4",
        "gemini-2.5-computer-use-preview-10-2025",
        "antigravity-preview-05-2026",
        "fastino/gliner2-pii",
        "nvidia/ising-calibration-1.5-31b",
        "bigcode/starcoder2-15b",
    ];
    for id in excluded {
        assert!(
            crate::providers::is_non_chat_model(id),
            "expected {id} to be excluded as non-chat"
        );
    }
    for chat_id in [
        "gemini-2.5-flash",
        "meta/llama-3.3-70b-instruct",
        "qwen/qwen3-coder:free",
    ] {
        assert!(
            !crate::providers::is_non_chat_model(chat_id),
            "expected chat model {chat_id} to remain allowed"
        );
    }

    let google_payload = json!({
        "models": [
            { "name": "models/lyria-4", "supportedGenerationMethods": ["generateContent"] },
            { "name": "models/gemini-2.5-computer-use-preview-10-2025", "supportedGenerationMethods": ["generateContent"] },
            { "name": "models/antigravity-preview-05-2026", "supportedGenerationMethods": ["generateContent"] },
            { "name": "models/gemini-2.5-flash", "supportedGenerationMethods": ["generateContent"] }
        ]
    });
    let parsed_g = crate::providers::parse_provider_models("google", &google_payload);
    assert_eq!(parsed_g.len(), 1);
    assert_eq!(parsed_g[0].id, "gemini-2.5-flash");

    let nim_payload = json!({
        "data": [
            { "id": "fastino/gliner2-pii" },
            { "id": "nvidia/ising-calibration-1.5-31b" },
            { "id": "bigcode/starcoder2-15b" },
            { "id": "meta/llama-3.3-70b-instruct" }
        ]
    });
    let parsed_nim = crate::providers::parse_provider_models("nvidia-nim", &nim_payload);
    assert_eq!(parsed_nim.len(), 1);
    assert_eq!(parsed_nim[0].id, "meta/llama-3.3-70b-instruct");
}

#[tokio::test]
async fn revolver_distinguishes_daily_quota_model_quota_zero_transient_429_and_clear_cooldown() {
    let or_models_hit: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let or_hits_clone = or_models_hit.clone();

    let mock_router = Router::new()
        .route(
            "/g-chat",
            post(|Json(body): Json<Value>| async move {
                let model = body.get("model").and_then(Value::as_str).unwrap_or("");
                if model == "gemini-pro-zero" {
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        Json(json!([{
                            "error": {
                                "code": 429,
                                "message": "You exceeded your current quota, limit: 0 for gemini-pro-zero"
                            }
                        }])),
                    )
                } else {
                    (
                        StatusCode::OK,
                        Json(json!({
                            "choices": [{ "message": { "content": "ok-from-sibling-google" } }],
                            "usage": { "prompt_tokens": 5, "completion_tokens": 4 }
                        })),
                    )
                }
            }),
        )
        .route(
            "/or-chat",
            post(move |Json(body): Json<Value>| {
                let hits = or_hits_clone.clone();
                async move {
                    let model = body
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    hits.lock().unwrap().push(model);
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        Json(json!({
                            "error": {
                                "code": 429,
                                "message": "Rate limit exceeded: free-models-per-day. Add 10 credits to unlock 1000 free model requests per day"
                            }
                        })),
                    )
                }
            }),
        )
        .route(
            "/groq-chat",
            post(|| async {
                (
                    StatusCode::OK,
                    Json(json!({
                        "choices": [{ "message": { "content": "ok-from-groq" } }],
                        "usage": { "prompt_tokens": 6, "completion_tokens": 3 }
                    })),
                )
            }),
        )
        .route(
            "/cb-chat",
            post(|| async {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({ "error": { "code": 429, "message": "Too Many Requests" } })),
                )
            }),
        );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "google".to_owned(),
        ov(None, Some(format!("http://{up_addr}/g-chat"))),
    );
    overrides.insert(
        "openrouter".to_owned(),
        ov(None, Some(format!("http://{up_addr}/or-chat"))),
    );
    overrides.insert(
        "groq".to_owned(),
        ov(None, Some(format!("http://{up_addr}/groq-chat"))),
    );
    overrides.insert(
        "cerebras".to_owned(),
        ov(None, Some(format!("http://{up_addr}/cb-chat"))),
    );
    let mut env = make_env("revolver-3way-429", overrides).await;
    env.handles.push(up_handle);
    env.app.set_daily_cooldown_secs(3600);

    let g_key = env
        .add_key("google", "AIzaSyRevolverThreeWayGoogle1234567")
        .await;
    let or_key = env
        .add_key("openrouter", "sk-or-v1-RevolverThreeWayOr123456789")
        .await;
    let gr_key = env
        .add_key("groq", "gsk_RevolverThreeWayGroq1234567890ab")
        .await;
    let cb_key = env
        .add_key("cerebras", "csk-RevolverThreeWayCerebras123456")
        .await;

    env.set_models(
        "google",
        &g_key,
        vec![
            pm("gemini-pro-zero", Some(1_000_000), true),
            pm("gemini-flash-ok", Some(1_000_000), false),
        ],
    );
    env.set_models(
        "openrouter",
        &or_key,
        vec![
            pm("openrouter/m1:free", Some(128_000), false),
            pm("openrouter/m2:free", Some(128_000), false),
        ],
    );
    env.set_models("groq", &gr_key, vec![pm("llama-ok", Some(128_000), false)]);
    env.set_models("cerebras", &cb_key, vec![pm("cb-model", Some(64_000), false)]);

    // Case 1: ModelQuotaZero (`limit: 0`) rotates to sibling model on the SAME Google API key.
    set_combo_core(
        &env.app,
        Some("g-sibling".into()),
        "Google Sibling",
        ComboRole::Worker,
        &[
            "google/gemini-pro-zero".to_owned(),
            "google/gemini-flash-ok".to_owned(),
        ],
        ThinkingLevel::Low,
    )
    .unwrap();
    let (s1, h1, _) = env.chat("combo/g-sibling", &[], json!({})).await;
    assert_eq!(s1, 200);
    assert_eq!(
        h1.get("x-arccode-model").and_then(|v| v.to_str().ok()),
        Some("gemini-flash-ok")
    );
    {
        let st = env.app.state.read().unwrap();
        let rec = &st.providers["google"].keys[0];
        assert_eq!(rec.status, KeyStatus::Active, "ModelQuotaZero must keep key Active");
        let cd_key = crate::state::candidate_cooldown_key("google", &g_key, "gemini-pro-zero");
        assert!(st.candidate_cooldowns.contains_key(&cd_key));
    }

    // Case 2: DailyQuotaExhausted skips sibling OpenRouter model on the same key and applies long cooldown.
    set_combo_core(
        &env.app,
        Some("or-daily".into()),
        "OR Daily",
        ComboRole::Worker,
        &[
            "openrouter/openrouter/m1:free".to_owned(),
            "openrouter/openrouter/m2:free".to_owned(),
            "groq/llama-ok".to_owned(),
        ],
        ThinkingLevel::Low,
    )
    .unwrap();
    let (s2, h2, _) = env.chat("combo/or-daily", &[], json!({})).await;
    assert_eq!(s2, 200);
    assert_eq!(
        h2.get("x-arccode-provider").and_then(|v| v.to_str().ok()),
        Some("groq")
    );
    assert_eq!(
        *or_models_hit.lock().unwrap(),
        vec!["openrouter/m1:free".to_owned()],
        "must skip sibling model on daily-exhausted key"
    );
    {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let st = env.app.state.read().unwrap();
        let rec = &st.providers["openrouter"].keys[0];
        assert_eq!(rec.status, KeyStatus::Cooldown);
        let remaining_secs = (rec.cooldown_until_ms.unwrap() - now_ms) / 1000;
        assert!(
            remaining_secs > 1800,
            "daily quota cooldown should be long (configured 3600s), got {remaining_secs}s"
        );
        let err = rec.last_error.as_deref().unwrap();
        assert!(!err.contains('\n') && !err.contains('{'));
    }

    // Case 3: POST /clear-cooldown resets both key cooldown and candidate cooldowns.
    let (clr_s, clr_body) = env
        .post_json(
            &format!("/api/v1/providers/openrouter/keys/{or_key}/clear-cooldown"),
            json!({}),
        )
        .await;
    assert_eq!(clr_s, 200, "clear-cooldown failed: {clr_body}");
    assert_eq!(clr_body["ok"], true);
    let (clr_g, clr_g_body) = env
        .post_json(
            &format!("/api/v1/providers/google/keys/{g_key}/clear-cooldown"),
            json!({}),
        )
        .await;
    assert_eq!(clr_g, 200);
    assert_eq!(clr_g_body["cleared_candidate_cooldowns"], 1);
    {
        let st = env.app.state.read().unwrap();
        let or_rec = &st.providers["openrouter"].keys[0];
        assert_eq!(or_rec.status, KeyStatus::Active);
        assert!(or_rec.cooldown_until_ms.is_none());
        assert!(or_rec.last_error.is_none());
        assert!(st.candidate_cooldowns.is_empty());
    }

    // Case 4: Generic transient 429 uses short bounded cooldown (<= MAX_COOLDOWN_SECS).
    let (s4, _, _) = env.chat("cerebras/cb-model", &[], json!({})).await;
    assert_eq!(s4, 503);
    {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let st = env.app.state.read().unwrap();
        let rec = &st.providers["cerebras"].keys[0];
        assert_eq!(rec.status, KeyStatus::Cooldown);
        let remaining_secs = (rec.cooldown_until_ms.unwrap() - now_ms) / 1000;
        assert!(
            remaining_secs <= MAX_COOLDOWN_SECS,
            "transient 429 must stay bounded (<= {MAX_COOLDOWN_SECS}s), got {remaining_secs}s"
        );
    }

    env.cleanup();
}

#[tokio::test]
async fn revolver_terminal_mixed_422_and_daily_429_returns_422_and_all_daily_quota_returns_402() {
    let mock_router = Router::new()
        .route(
            "/nim-chat",
            post(|| async {
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({
                        "error": { "message": "input rejected by content safety screening" }
                    })),
                )
            }),
        )
        .route(
            "/g-chat",
            post(|| async {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!([{
                        "error": {
                            "code": 429,
                            "message": "You exceeded your current quota, please check your plan and billing details.\nhttps://ai.google.dev/gemini-api/docs/rate-limits"
                        }
                    }])),
                )
            }),
        )
        .route(
            "/or-chat",
            post(|| async {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({
                        "error": {
                            "code": 429,
                            "message": "Rate limit exceeded: free-models-per-day. Add 10 credits to unlock 1000 free model requests per day"
                        }
                    })),
                )
            }),
        );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "nvidia-nim".to_owned(),
        ov(None, Some(format!("http://{up_addr}/nim-chat"))),
    );
    overrides.insert(
        "google".to_owned(),
        ov(None, Some(format!("http://{up_addr}/g-chat"))),
    );
    overrides.insert(
        "openrouter".to_owned(),
        ov(None, Some(format!("http://{up_addr}/or-chat"))),
    );
    let mut env = make_env("terminal-mixed-422-402", overrides).await;
    env.handles.push(up_handle);

    let nim_key = env
        .add_key("nvidia-nim", "nvapi-MixedTerminalNimKey1234567890ab")
        .await;
    let g_key = env
        .add_key("google", "AIzaSyMixedTerminalGoogleKey12345678")
        .await;
    let or_key = env
        .add_key("openrouter", "sk-or-v1-MixedTerminalOrKey123456789")
        .await;
    env.set_models("nvidia-nim", &nim_key, vec![pm("nim-a", Some(128_000), false)]);
    env.set_models("google", &g_key, vec![pm("gemini-pro", Some(1_000_000), true)]);
    env.set_models(
        "openrouter",
        &or_key,
        vec![pm("openrouter/free-m:free", Some(128_000), false)],
    );

    // Subtest A: Mixed 422 (NIM) + 429 daily (Google) + 429 free-models-per-day (OpenRouter)
    // -> terminal HTTP 422 with consolidated 3-provider summary.
    set_combo_core(
        &env.app,
        Some("mixed-terminal".into()),
        "Mixed Terminal",
        ComboRole::Worker,
        &[
            "nvidia-nim/nim-a".to_owned(),
            "google/gemini-pro".to_owned(),
            "openrouter/openrouter/free-m:free".to_owned(),
        ],
        ThinkingLevel::Low,
    )
    .unwrap();
    let (status_a, _, body_a) = env.chat("combo/mixed-terminal", &[], json!({})).await;
    assert_eq!(status_a, 422, "mixed terminal 422 + daily 429 must return 422: {body_a}");
    assert_eq!(body_a["error"]["code"], "content_safety_rejected");
    assert_eq!(body_a["error"]["retryable"], false);
    let msg_a = body_a["error"]["message"].as_str().unwrap();
    assert!(msg_a.contains("nvidia-nim"), "missing nvidia-nim in summary: {msg_a}");
    assert!(msg_a.contains("google"), "missing google in summary: {msg_a}");
    assert!(msg_a.contains("openrouter"), "missing openrouter in summary: {msg_a}");
    assert_eq!(body_a["error"]["provider_errors"].as_array().unwrap().len(), 3);

    // Clear cooldowns for Subtest B: all-daily-quota-exhausted -> terminal HTTP 402.
    let _ = env
        .post_json(
            &format!("/api/v1/providers/google/keys/{g_key}/clear-cooldown"),
            json!({}),
        )
        .await;
    let _ = env
        .post_json(
            &format!("/api/v1/providers/openrouter/keys/{or_key}/clear-cooldown"),
            json!({}),
        )
        .await;

    set_combo_core(
        &env.app,
        Some("daily-only".into()),
        "Daily Only",
        ComboRole::Worker,
        &[
            "google/gemini-pro".to_owned(),
            "openrouter/openrouter/free-m:free".to_owned(),
        ],
        ThinkingLevel::Low,
    )
    .unwrap();
    let (status_b, _, body_b) = env.chat("combo/daily-only", &[], json!({})).await;
    assert_eq!(status_b, 402, "all daily quota exhausted must return 402: {body_b}");
    assert_eq!(body_b["error"]["code"], "quota_exhausted");
    assert_eq!(body_b["error"]["retryable"], false);
    let msg_b = body_b["error"]["message"].as_str().unwrap();
    assert!(msg_b.contains("google") && msg_b.contains("openrouter"), "{msg_b}");

    env.cleanup();
}

#[test]
fn format_concise_provider_error_cleans_multiline_google_json_array_and_caps_length() {
    let raw_google = r#"[
  {
    "error": {
      "code": 429,
      "message": "You exceeded your current quota, please check your plan and billing details.\nFor more information on this error, head to: https://ai.google.dev/gemini-api/docs/rate-limits.",
      "status": "RESOURCE_EXHAUSTED"
    }
  }
]"#;
    let clean = crate::prober::format_concise_provider_error(Some(429), raw_google);
    assert!(clean.starts_with("HTTP 429: You exceeded your current quota"), "got: {clean}");
    assert!(!clean.contains('\n') && !clean.contains('\r'), "must be 1 line: {clean}");
    assert!(
        !clean.contains('{') && !clean.contains('}') && !clean.contains('[') && !clean.contains(']'),
        "must not contain raw JSON punctuation: {clean}"
    );
    assert!(clean.len() <= 140, "must be <= 140 bytes, got {}: {clean}", clean.len());

    let truncated_raw = "[\n  {\n    \"error\": {\n      \"message\": \"Rate limit exceeded: free-models-per-day";
    let clean_trunc = crate::prober::format_concise_provider_error(Some(429), truncated_raw);
    assert!(clean_trunc.starts_with("HTTP 429: Rate limit exceeded: free-models-per-day"));
    assert!(!clean_trunc.contains('{') && !clean_trunc.contains('[') && !clean_trunc.contains('\n'));
    assert!(clean_trunc.len() <= 140);
}

#[tokio::test]
async fn prober_ttl_cache_skips_recent_404_and_force_refresh_reprobes_and_clears_cooldown() {
    let dead_hits = Arc::new(AtomicUsize::new(0));
    let dead_hits_clone = dead_hits.clone();

    let mock_router = Router::new()
        .route(
            "/models",
            get(|| async {
                Json(json!({
                    "data": [
                        { "id": "live-ok" },
                        { "id": "dead-404" }
                    ]
                }))
            }),
        )
        .route(
            "/chat",
            post(move |Json(body): Json<Value>| {
                let hits = dead_hits_clone.clone();
                async move {
                    let model = body.get("model").and_then(Value::as_str).unwrap_or("");
                    if model == "dead-404" {
                        hits.fetch_add(1, Ordering::SeqCst);
                        (
                            StatusCode::NOT_FOUND,
                            Json(json!({ "error": { "message": "model not found" } })),
                        )
                    } else {
                        (
                            StatusCode::OK,
                            Json(json!({ "choices": [{ "message": { "content": "ok" } }] })),
                        )
                    }
                }
            }),
        );
    let (up_addr, up_handle) = spawn_mock(mock_router).await;

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "cerebras".to_owned(),
        ov(
            Some(format!("http://{up_addr}/models")),
            Some(format!("http://{up_addr}/chat")),
        ),
    );
    let mut env = make_env("prober-ttl-force", overrides).await;
    env.handles.push(up_handle);

    let k1 = env
        .add_key("cerebras", "csk-ProberTtlForceTestKey1234567890")
        .await;
    // First refresh probes dead-404 once.
    let (s1, _) = env
        .post_json("/api/v1/providers/cerebras/refresh", json!({}))
        .await;
    assert_eq!(s1, 200);
    assert_eq!(dead_hits.load(Ordering::SeqCst), 1);

    // Second normal refresh (force=false) MUST reuse 15-min TTL cache and NOT re-probe dead-404.
    let (s2, _) = env
        .post_json("/api/v1/providers/cerebras/refresh", json!({}))
        .await;
    assert_eq!(s2, 200);
    assert_eq!(
        dead_hits.load(Ordering::SeqCst),
        1,
        "normal refresh within 15m TTL must reuse cached 404"
    );

    // Put key into cooldown, then call force=true refresh: must clear cooldown AND re-probe dead-404.
    {
        let mut st = env.app.state.write().unwrap();
        let rec = st.providers.get_mut("cerebras").unwrap()
            .keys
            .iter_mut()
            .find(|k| k.key_id == k1)
            .unwrap();
        rec.status = KeyStatus::Cooldown;
        rec.cooldown_until_ms = Some(chrono::Utc::now().timestamp_millis() + 3_600_000);
    }
    let (s3, _) = env
        .post_json("/api/v1/providers/cerebras/refresh?force=true", json!({}))
        .await;
    assert_eq!(s3, 200);
    assert_eq!(
        dead_hits.load(Ordering::SeqCst),
        2,
        "force=true refresh must bypass 15m TTL cache and re-probe"
    );
    {
        let st = env.app.state.read().unwrap();
        let rec = st.providers["cerebras"]
            .keys
            .iter()
            .find(|k| k.key_id == k1)
            .unwrap();
        assert_eq!(rec.status, KeyStatus::Active);
        assert!(rec.cooldown_until_ms.is_none());
    }

    env.cleanup();
}





