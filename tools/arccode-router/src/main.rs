mod catalog;
mod grill;
mod memory;
mod orchestration;
mod packs;
mod policy;
mod prober;
mod providers;
mod redact;
mod revolver;
mod sandbox;
mod server;
mod state;
mod vault;
#[cfg(windows)]
mod win_job;

use crate::prober::DEFAULT_PROBE_TIMEOUT;
use crate::providers::PROVIDERS;
use crate::redact::SecretRedactor;
use crate::revolver::DEFAULT_KEEPALIVE_INTERVAL;
use crate::server::{
    AppServerState, add_key_core, build_providers_view, ensure_local_token, refresh_provider_core,
    remove_key_core, serve_daemon, set_combo_core,
};
use crate::state::{AppPaths, ComboRole, ThinkingLevel, sort_models};
use crate::vault::default_vault;
use clap::{Parser, Subcommand, ValueEnum};
use reqwest::Client;
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::{Arc, RwLock};

#[derive(Parser)]
#[command(name = "arccode-router", version = env!("CARGO_PKG_VERSION"))]
#[command(about = "ARCapp / ArcCode local secure vault, model prober, and Revolver router")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start local OpenAI-compatible Revolver HTTP daemon
    Serve {
        #[arg(long, default_value_t = 18765)]
        port: u16,
    },
    /// Show router daemon and configuration status
    Status,
    /// Show supported free providers, privacy notices, masked keys, and probed models
    Providers {
        #[arg(long)]
        json: bool,
    },
    /// Manage API keys securely in Windows Credential Manager
    Key {
        #[command(subcommand)]
        action: KeyCommands,
    },
    /// Refresh catalog and re-probe all keys for one provider (removes ghost models)
    Refresh {
        #[arg(long)]
        provider: String,
        #[arg(long)]
        skip_probe: bool,
    },
    /// Toggle favorite star on a model
    Favorite {
        #[arg(long)]
        provider: String,
        #[arg(long)]
        model: String,
        #[arg(long)]
        off: bool,
    },
    /// Manage model combos (Orquestador / Obreros)
    Combo {
        #[command(subcommand)]
        action: ComboCommands,
    },
    /// Synchronize <ARCAPP_HOME>\arccode\config\opencode.json with verified green models
    SyncConfig,
}

#[derive(Subcommand)]
enum KeyCommands {
    /// Store an API key in Windows Credential Manager and run 20s model probe
    Add {
        #[arg(long)]
        provider: String,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        api_key: Option<String>,
        #[arg(long)]
        api_key_stdin: bool,
        #[arg(long)]
        skip_probe: bool,
    },
    /// List configured masked keys (never reveals secrets)
    List {
        #[arg(long)]
        provider: Option<String>,
    },
    /// Remove an API key from state and Windows Credential Manager
    Remove {
        #[arg(long)]
        provider: String,
        #[arg(long)]
        key_id: String,
    },
}

#[derive(Clone, ValueEnum)]
enum CliRole {
    Orchestrator,
    Worker,
}

#[derive(Clone, ValueEnum)]
enum CliThinking {
    Low,
    Medium,
    High,
}

#[derive(Subcommand)]
enum ComboCommands {
    Set {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        name: String,
        #[arg(long, value_enum, default_value_t = CliRole::Worker)]
        role: CliRole,
        /// Comma-separated list of <provider>/<model>
        #[arg(long)]
        models: String,
        #[arg(long, value_enum, default_value_t = CliThinking::Medium)]
        thinking: CliThinking,
    },
    List,
    Delete {
        #[arg(long)]
        id: String,
    },
}

fn build_cli_state(paths: AppPaths) -> Result<Arc<AppServerState>, String> {
    paths.ensure_dirs()?;
    let vault: Arc<dyn crate::vault::VaultBackend> = Arc::from(default_vault());
    let local_token = ensure_local_token(&paths, vault.as_ref())?;
    let state = paths.load_state()?;
    let redactor = Arc::new(SecretRedactor::new());
    redactor.register(&local_token);
    for prov in state.providers.values() {
        for key in &prov.keys {
            if let Ok(Some(secret)) = vault.read(&key.credential_target) {
                redactor.register(&secret);
            }
        }
    }
    Ok(Arc::new(AppServerState {
        paths,
        vault,
        http_client: Client::builder()
            .user_agent("ARCapp-ArcCode-Router/0.1")
            .build()
            .map_err(|e| format!("Error inicializando cliente HTTP: {e}"))?,
        state: Arc::new(RwLock::new(state)),
        redactor,
        local_token,
        endpoint_overrides: BTreeMap::new(),
        models_dev_url: None,
        probe_timeout: DEFAULT_PROBE_TIMEOUT,
        keepalive_interval: DEFAULT_KEEPALIVE_INTERVAL,
    }))
}

async fn active_daemon_client(paths: &AppPaths) -> Option<(Client, String)> {
    let runtime = paths.read_runtime().ok().flatten()?;
    let base = runtime.base_url.trim_end_matches('/').to_owned();
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .ok()?;
    let ok = client
        .get(format!("{base}/api/v1/health"))
        .timeout(std::time::Duration::from_secs(2))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success());
    ok.then_some((client, base))
}

async fn forward_daemon(
    app: &AppServerState,
    method: reqwest::Method,
    path: &str,
    body: Option<serde_json::Value>,
) -> Option<Result<serde_json::Value, String>> {
    let (client, base) = active_daemon_client(&app.paths).await?;
    let mut req = client
        .request(method, format!("{base}{path}"))
        .bearer_auth(&app.local_token);
    if let Some(payload) = body {
        req = req.json(&payload);
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => return Some(Err(app.redactor.redact(&format!("Error comunicando con daemon activo: {e}")))),
    };
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let parsed: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|_| json!({ "raw": text }));
    if !status.is_success() {
        let msg = parsed
            .pointer("/error/message")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("HTTP {}: {text}", status.as_u16()));
        return Some(Err(app.redactor.redact(&msg)));
    }
    Some(Ok(parsed))
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let paths = AppPaths::resolve_default();

    match cli.command {
        Commands::Serve { port } => {
            let vault: Arc<dyn crate::vault::VaultBackend> = Arc::from(default_vault());
            if let Err(e) = serve_daemon(paths, vault, port).await {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        Commands::Status => {
            let runtime = paths.read_runtime().ok().flatten();
            let alive = if let Some(rt) = &runtime {
                let url = format!("{}/api/v1/health", rt.base_url.trim_end_matches('/'));
                Client::new()
                    .get(url)
                    .timeout(std::time::Duration::from_secs(2))
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success())
            } else {
                false
            };
            let state = paths.load_state().unwrap_or_default();
            let keys_count: usize = state.providers.values().map(|p| p.keys.len()).sum();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "alive": alive,
                    "runtime": runtime,
                    "arcapp_home": paths.arcapp_home,
                    "opencode_config": paths.opencode_config_file,
                    "configured_keys": keys_count,
                    "combos": state.combos.len(),
                    "usage": state.usage,
                }))
                .unwrap()
            );
        }
        Commands::Providers { json: as_json } => {
            let state = paths.load_state().unwrap_or_default();
            let view = build_providers_view(&state);
            if as_json {
                println!("{}", serde_json::to_string_pretty(&view).unwrap());
                return;
            }
            for spec in PROVIDERS {
                println!("=== {} [{}] ({}) ===", spec.display_name, spec.id, spec.tier);
                println!("  Privacidad: {}", spec.privacy_notice);
                if let Some(pstate) = state.providers.get(spec.id) {
                    if pstate.keys.is_empty() {
                        println!("  Claves: ninguna configurada");
                    }
                    for (idx, k) in pstate.keys.iter().enumerate() {
                        let slot = if idx == pstate.active_index { "Activa" } else { "Respaldo" };
                        println!(
                            "  - {} [{}] ({}) · {} · estado: {:?}",
                            k.label, k.key_id, k.fingerprint, slot, k.status
                        );
                        for m in &k.models {
                            let fav = if state.favorites.contains(&format!("{}/{}", spec.id, m.id)) {
                                "★"
                            } else {
                                " "
                            };
                            let mark = if m.status.is_green() { "[VERDE]" } else { "[DESCARTADO]" };
                            println!("      {mark} {fav} {} — {}", m.id, m.status_label);
                        }
                    }
                } else {
                    println!("  Claves: ninguna configurada");
                }
            }
        }
        Commands::Key { action } => {
            let app = match build_cli_state(paths) {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            match action {
                KeyCommands::Add {
                    provider,
                    label,
                    api_key,
                    api_key_stdin,
                    skip_probe,
                } => {
                    let raw_secret = if api_key_stdin {
                        let mut buf = String::new();
                        if let Err(e) = std::io::stdin().read_to_string(&mut buf) {
                            eprintln!("Error leyendo stdin: {e}");
                            std::process::exit(1);
                        }
                        buf
                    } else if let Some(k) = api_key {
                        k
                    } else {
                        eprintln!("Debes pasar --api-key <clave> o --api-key-stdin.");
                        std::process::exit(2);
                    };
                    let forwarded = forward_daemon(
                        &app,
                        reqwest::Method::POST,
                        &format!("/api/v1/providers/{provider}/keys"),
                        Some(json!({
                            "api_key": raw_secret.trim(),
                            "label": label,
                            "skip_probe": skip_probe,
                        })),
                    )
                    .await;
                    let result = match forwarded {
                        Some(r) => r,
                        None => add_key_core(&app, &provider, &raw_secret, label, skip_probe).await,
                    };
                    match result {
                        Ok(res) => println!("{}", serde_json::to_string_pretty(&res).unwrap()),
                        Err(e) => {
                            eprintln!("{}", app.redactor.redact(&e));
                            std::process::exit(1);
                        }
                    }
                }
                KeyCommands::List { provider } => {
                    let state = app.state.read().expect("state lock");
                    let mut out = Vec::new();
                    for (pid, pstate) in &state.providers {
                        if provider
                            .as_deref()
                            .is_some_and(|filter| filter != pid)
                        {
                            continue;
                        }
                        for (idx, k) in pstate.keys.iter().enumerate() {
                            out.push(json!({
                                "provider": pid,
                                "key_id": k.key_id,
                                "label": k.label,
                                "fingerprint": k.fingerprint,
                                "active_slot": idx == pstate.active_index,
                                "status": k.status,
                                "green_models": k.models.iter().filter(|m| m.status.is_green()).count(),
                                "total_models": k.models.len(),
                            }));
                        }
                    }
                    println!("{}", serde_json::to_string_pretty(&out).unwrap());
                }
                KeyCommands::Remove { provider, key_id } => {
                    let forwarded = forward_daemon(
                        &app,
                        reqwest::Method::DELETE,
                        &format!("/api/v1/providers/{provider}/keys/{key_id}"),
                        None,
                    )
                    .await;
                    match forwarded {
                        Some(Ok(res)) => println!("{}", serde_json::to_string_pretty(&res).unwrap()),
                        Some(Err(e)) => {
                            eprintln!("{}", app.redactor.redact(&e));
                            std::process::exit(1);
                        }
                        None => match remove_key_core(&app, &provider, &key_id) {
                            Ok(removed) => {
                                println!("{}", serde_json::to_string_pretty(&json!({ "ok": true, "removed": removed })).unwrap());
                            }
                            Err(e) => {
                                eprintln!("{}", app.redactor.redact(&e));
                                std::process::exit(1);
                            }
                        },
                    }
                }
            }
        }
        Commands::Refresh { provider, skip_probe } => {
            let app = match build_cli_state(paths) {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            let suffix = if skip_probe { "?skip_probe=true" } else { "" };
            if let Some(res) = forward_daemon(
                &app,
                reqwest::Method::POST,
                &format!("/api/v1/providers/{provider}/refresh{suffix}"),
                None,
            )
            .await
            {
                match res {
                    Ok(val) => {
                        let summary = val.get("summary").cloned().unwrap_or(val);
                        println!("{}", serde_json::to_string_pretty(&summary).unwrap());
                    }
                    Err(e) => {
                        eprintln!("{}", app.redactor.redact(&e));
                        std::process::exit(1);
                    }
                }
                return;
            }
            match refresh_provider_core(&app, &provider, skip_probe).await {
                Ok(summary) => println!("{}", serde_json::to_string_pretty(&summary).unwrap()),
                Err(e) => {
                    eprintln!("{}", app.redactor.redact(&e));
                    std::process::exit(1);
                }
            }
        }
        Commands::Favorite { provider, model, off } => {
            let app = match build_cli_state(paths) {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            let spec = match crate::providers::find_provider(&provider) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            if let Some(res) = forward_daemon(
                &app,
                reqwest::Method::POST,
                "/api/v1/favorites",
                Some(json!({
                    "provider": spec.id,
                    "model": model.trim(),
                    "enabled": !off,
                })),
            )
            .await
            {
                if let Err(e) = res {
                    eprintln!("{}", app.redactor.redact(&e));
                    std::process::exit(1);
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "ok": true, "provider": spec.id, "model": model.trim(), "favorite": !off })).unwrap()
                );
                return;
            }
            {
                let mut state = app.state.write().expect("state lock");
                let canonical = format!("{}/{}", spec.id, model.trim());
                if off {
                    state.favorites.remove(&canonical);
                } else {
                    state.favorites.insert(canonical);
                }
                let favorites = state.favorites.clone();
                if let Some(p) = state.providers.get_mut(spec.id) {
                    for k in &mut p.keys {
                        sort_models(spec.id, &mut k.models, &favorites);
                    }
                }
            }
            if let Err(e) = app.persist_and_sync(None) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({ "ok": true, "provider": spec.id, "model": model.trim(), "favorite": !off })).unwrap()
            );
        }
        Commands::Combo { action } => {
            let app = match build_cli_state(paths) {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            match action {
                ComboCommands::Set {
                    id,
                    name,
                    role,
                    models,
                    thinking,
                } => {
                    let parsed_models: Vec<String> = models
                        .split(',')
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect();
                    let role = match role {
                        CliRole::Orchestrator => ComboRole::Orchestrator,
                        CliRole::Worker => ComboRole::Worker,
                    };
                    let thinking = match thinking {
                        CliThinking::Low => ThinkingLevel::Low,
                        CliThinking::Medium => ThinkingLevel::Medium,
                        CliThinking::High => ThinkingLevel::High,
                    };
                    if let Some(res) = forward_daemon(
                        &app,
                        reqwest::Method::POST,
                        "/api/v1/combos",
                        Some(json!({
                            "id": id,
                            "name": name,
                            "role": role,
                            "models": parsed_models,
                            "thinking": thinking,
                        })),
                    )
                    .await
                    {
                        match res {
                            Ok(val) => {
                                let combo = val.get("combo").cloned().unwrap_or(val);
                                println!("{}", serde_json::to_string_pretty(&combo).unwrap());
                            }
                            Err(e) => {
                                eprintln!("{e}");
                                std::process::exit(1);
                            }
                        }
                        return;
                    }
                    match set_combo_core(&app, id, &name, role, &parsed_models, thinking) {
                        Ok(combo) => println!("{}", serde_json::to_string_pretty(&combo).unwrap()),
                        Err(e) => {
                            eprintln!("{e}");
                            std::process::exit(1);
                        }
                    }
                }
                ComboCommands::List => {
                    let state = app.state.read().expect("state lock");
                    println!("{}", serde_json::to_string_pretty(&state.combos).unwrap());
                }
                ComboCommands::Delete { id } => {
                    if let Some(res) = forward_daemon(
                        &app,
                        reqwest::Method::DELETE,
                        &format!("/api/v1/combos/{id}"),
                        None,
                    )
                    .await
                    {
                        match res {
                            Ok(val) => println!("{}", serde_json::to_string_pretty(&val).unwrap()),
                            Err(e) => {
                                eprintln!("{e}");
                                std::process::exit(1);
                            }
                        }
                        return;
                    }
                    {
                        let mut state = app.state.write().expect("state lock");
                        state.combos.retain(|c| c.id != id);
                    }
                    let _ = app.persist_and_sync(None);
                    println!("{}", serde_json::to_string_pretty(&json!({ "ok": true, "deleted": id })).unwrap());
                }
            }
        }
        Commands::SyncConfig => {
            let app = match build_cli_state(paths) {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            if let Err(e) = app.persist_and_sync(None) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({ "ok": true, "opencode_config": app.paths.opencode_config_file })).unwrap()
            );
        }
    }
}

#[cfg(test)]
mod tests;
