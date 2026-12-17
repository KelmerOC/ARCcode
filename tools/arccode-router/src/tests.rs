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
