//! ARCcode Local Authenticated Daemon & Clean Herdr Launcher (`ADR-002`, `ADR-007`, `ADR-011`).
//!
//! - `server`: exposes a localhost-only `axum` API on `127.0.0.1:0` guarded by an ephemeral
//!   per-session bearer token so UI layers (`herdr-app`) never access OS keyring or raw API keys.
//! - `launcher`: orchestrates isolated `HERDR_APP_HOME`, purges `win98` (`CC-BY-SA-3.0`) assets,
//!   skips the upstream Herdr welcome modal, starts `arccode-daemon` + `herdr-core` + `herdr-app`,
//!   and guarantees `#638` zero-orphan session-labeled teardown on exit.

pub mod launcher;
pub mod server;

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

/// Generates a 512-bit (128-hex-char) ephemeral session token backed by OS CSPRNG via `RandomState`.
pub fn generate_ephemeral_token() -> String {
    let mut out = String::with_capacity(64);
    for idx in 0..4u64 {
        let mut h1 = RandomState::new().build_hasher();
        h1.write_u64(idx);
        let a = h1.finish();
        let b = RandomState::new().build_hasher().finish();
        out.push_str(&format!("{a:016x}{b:016x}"));
    }
    out
}

/// Generates a short human-readable unique ARCcode session ID.
pub fn generate_session_id() -> String {
    let r = RandomState::new().build_hasher().finish();
    format!("arccode-{:08x}", (r & 0xffff_ffff) as u32)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use arccode_core::model_discovery::{DiscoveredModel, ModelProbeStatus};
    use arccode_runtime::discovery::{DiscoveryBoxFuture, ModelDiscoveryFetcher, ProbeBoxFuture};
    use arccode_runtime::providers::{LlmRequest, LlmTransport, StreamBoxFuture, StreamChunk};
    use arccode_storage::AppPaths;
    use arccode_storage::db::StorageDb;
    use arccode_storage::secrets::{InMemorySecretStore, SecretStore};

    use crate::launcher::{SessionBootstrapFile, prepare_herdr_home};
    use crate::server::{DaemonConfig, DaemonServer};
    use crate::{generate_ephemeral_token, generate_session_id};

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "arccode_daemon_test_{name}_{}_{}",
                std::process::id(),
                nanos
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp test dir");
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    struct StubFetcher;
    impl ModelDiscoveryFetcher for StubFetcher {
        fn fetch_models<'a>(
            &'a self,
            _provider_id: &'a str,
            _api_key: Option<&'a str>,
            _base_url: Option<&'a str>,
        ) -> DiscoveryBoxFuture<'a> {
            Box::pin(async { Ok(Vec::<DiscoveredModel>::new()) })
        }

        fn probe_model_free_tier<'a>(
            &'a self,
            _provider_id: &'a str,
            _model_id: &'a str,
            _api_key: Option<&'a str>,
            _base_url: Option<&'a str>,
        ) -> ProbeBoxFuture<'a> {
            Box::pin(async { ModelProbeStatus::VerifiedFree })
        }
    }

    struct StubTransport;
    impl LlmTransport for StubTransport {
        fn send_stream<'a>(&'a self, _request: &'a LlmRequest) -> StreamBoxFuture<'a> {
            Box::pin(async {
                let (tx, rx) = tokio::sync::mpsc::channel(4);
                let _ = tx
                    .send(Ok(StreamChunk::TextDelta(String::from("ok"))))
                    .await;
                Ok(rx)
            })
        }
    }

    #[tokio::test]
    async fn daemon_auth_rejects_unauthenticated_and_never_leaks_keyring_secrets() {
        let base = TempDirGuard::new("auth_secrets");
        let proj = TempDirGuard::new("proj");
        let paths = AppPaths::from_root(&base.path);
        let token = generate_ephemeral_token();
        assert_eq!(token.len(), 128);

        let cfg = DaemonConfig {
            project_dir: proj.path.clone(),
            paths,
            session_id: generate_session_id(),
            session_token: token.clone(),
            hc_binary: None,
            hc_session: None,
            ollama_base_url: String::from("http://127.0.0.1:11434"),
        };

        let db = StorageDb::open_in_memory().expect("db");
        let secrets = Arc::new(InMemorySecretStore::default());
        let secrets_dyn: Arc<dyn SecretStore> = secrets.clone();
        let fetcher: Arc<dyn ModelDiscoveryFetcher> = Arc::new(StubFetcher);
        let transport: Arc<dyn LlmTransport> = Arc::new(StubTransport);

        let mut srv = DaemonServer::start_with_deps(cfg, db, secrets_dyn, fetcher, transport)
            .await
            .expect("start daemon");

        let client = reqwest::Client::new();
        let health = client
            .get(format!("{}/health", srv.base_url))
            .send()
            .await
            .expect("health");
        assert_eq!(health.status(), reqwest::StatusCode::OK);

        // Missing or wrong bearer token -> strictly 401.
        let unauth = client
            .get(format!("{}/api/state", srv.base_url))
            .send()
            .await
            .expect("unauth state");
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

        let wrong_auth = client
            .get(format!("{}/api/state", srv.base_url))
            .bearer_auth("wrong-token")
            .send()
            .await
            .expect("wrong auth state");
        assert_eq!(wrong_auth.status(), reqwest::StatusCode::UNAUTHORIZED);

        // Save key via authenticated API -> persisted in SecretStore, NEVER exposed in JSON responses.
        let raw_secret = "sk-or-v1-supersecret-arccode-99887766";
        let save_resp = client
            .post(format!("{}/api/providers/openrouter/key", srv.base_url))
            .bearer_auth(&token)
            .header("Content-Type", "application/json")
            .body(serde_json::json!({ "api_key": raw_secret }).to_string())
            .send()
            .await
            .expect("save key");
        assert_eq!(save_resp.status(), reqwest::StatusCode::OK);
        let save_text = save_resp.text().await.expect("save body");
        assert!(
            !save_text.contains("supersecret") && !save_text.contains("99887766"),
            "API key leaked in POST response: {save_text}"
        );
        assert_eq!(
            secrets.get_secret("provider.openrouter").expect("get"),
            Some(raw_secret.to_string())
        );

        let state_resp = client
            .get(format!("{}/api/state", srv.base_url))
            .bearer_auth(&token)
            .send()
            .await
            .expect("state");
        assert_eq!(state_resp.status(), reqwest::StatusCode::OK);
        let state_text = state_resp.text().await.expect("state body");
        assert!(
            !state_text.contains("supersecret") && !state_text.contains("sk-or-v1-"),
            "API key leaked in GET /api/state: {state_text}"
        );
        assert!(state_text.contains("\"has_key\":true"));

        srv.shutdown().await;
    }

    #[test]
    fn prepare_herdr_home_writes_clean_config_skips_welcome_and_purges_win98() {
        let root = TempDirGuard::new("herdr_home");
        let herdr_home = root.path.join("home");
        let ui_src = root.path.join("ui-src");
        fs::create_dir_all(ui_src.join("layouts")).expect("mk layouts");
        fs::write(ui_src.join("layouts").join("arccode.json"), "{}").expect("layout");

        // Pre-seed win98 CC-BY-SA-3.0 font directory to prove purge removes it.
        let win98_dir = herdr_home.join("mods").join("win98").join("fonts");
        fs::create_dir_all(&win98_dir).expect("mk win98");
        fs::write(win98_dir.join("w95fa.ttf"), b"font-bytes").expect("font");

        let bootstrap = SessionBootstrapFile {
            api_url: String::from("http://127.0.0.1:43210"),
            session_token: String::from("tok-session-only"),
            session_id: String::from("arccode-deadbeef"),
            project_dir: String::from("D:/Test-repos/LlmCode"),
        };

        prepare_herdr_home(&herdr_home, &ui_src, &bootstrap).expect("prepare_herdr_home");

        assert!(
            !herdr_home.join("mods").join("win98").exists(),
            "mods/win98 must be purged"
        );
        assert!(herdr_home.join("layouts").join("arccode.json").is_file());

        let settings: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(herdr_home.join("settings.json")).expect("read settings"),
        )
        .expect("parse settings");
        assert_eq!(settings["telemetry"], serde_json::json!(false));
        assert_eq!(settings["updates"], serde_json::json!("off"));

        let shared: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(herdr_home.join("shared.json")).expect("read shared"),
        )
        .expect("parse shared");
        assert_eq!(shared["frame.welcomed"], serde_json::json!("finished"));
        assert_eq!(shared["layout"], serde_json::json!("arccode"));

        let notes: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(herdr_home.join("update-notes.json")).expect("read notes"),
        )
        .expect("parse notes");
        assert_eq!(notes["last_run"], serde_json::json!("0.1.21"));

        let session_raw =
            fs::read_to_string(herdr_home.join("arccode-session.json")).expect("read session");
        assert!(session_raw.contains("tok-session-only"));
        assert!(!session_raw.contains("sk-or-v1"));
    }
}
