//! Clean Windows/cross-platform launcher for ARCcode (`ADR-002`, `ADR-007`, `ADR-011`).
//!
//! Ensures:
//! - `.local-vendor/herdr/core` is prepended to session `PATH` (preventing "Herdr needs herdr-core").
//! - `DO_NOT_TRACK=1`, `HERDR_TELEMETRY=0`, `HERDR_APP_NO_UPDATE=1`, `telemetry: false`, `updates: "off"`.
//! - `shared.json` pre-seeds `"frame.welcomed": "finished"` and `"layout": "arccode"` (zero welcome screen).
//! - `HERDR_APP_HOME/mods/win98` (`CC-BY-SA-3.0`) is purged before boot, right after boot, and on exit.
//! - Zero orphan terminals (`#638`): only `arccode_session=<id>` labeled terminals are cleaned on exit.

use std::collections::BTreeSet;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use arccode_runtime::herdr_bridge::{HerdrBridge, HerdrBridgeConfig};
use arccode_runtime::platform;
use arccode_storage::AppPaths;
use serde::Serialize;

use crate::server::{DaemonConfig, DaemonServer};
use crate::{generate_ephemeral_token, generate_session_id};

/// Discovered local vendor Herdr binaries and ARCcode AGY mod suite.
#[derive(Debug, Clone)]
pub struct VendorHerdrPaths {
    pub core_dir: PathBuf,
    pub hc_binary: PathBuf,
    pub herdr_app_binary: PathBuf,
    pub ui_source_dir: PathBuf,
}

/// Sanitized session metadata read by `herdr-app` mods (contains ZERO API keys).
#[derive(Debug, Clone, Serialize)]
pub struct SessionBootstrapFile {
    pub api_url: String,
    pub session_token: String,
    pub session_id: String,
    pub project_dir: String,
}

/// CLI options for `arccode-launcher`.
#[derive(Debug, Clone, Default)]
pub struct LauncherOptions {
    pub project_dir: Option<PathBuf>,
    pub herdr_home: Option<PathBuf>,
    pub smoke_exit_secs: Option<u64>,
}

fn hc_filename() -> &'static str {
    if cfg!(windows) { "hc.exe" } else { "hc" }
}

fn herdr_app_filename() -> &'static str {
    if cfg!(windows) {
        "herdr-app.exe"
    } else {
        "herdr-app"
    }
}

/// Resolves `.local-vendor/herdr/{core,app}` and `ui/herdr-agy` from repo/cwd/exe ancestors.
pub fn resolve_vendor_paths(project_dir: Option<&Path>) -> Result<VendorHerdrPaths, String> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(p) = project_dir {
        roots.push(p.to_path_buf());
    }
    if let Ok(cwd) = env::current_dir() {
        roots.push(cwd);
    }
    if let Ok(exe) = env::current_exe() {
        let mut cur = exe.parent();
        for _ in 0..4 {
            if let Some(dir) = cur {
                roots.push(dir.to_path_buf());
                cur = dir.parent();
            } else {
                break;
            }
        }
    }

    let mut seen = BTreeSet::new();
    for root in roots {
        if !seen.insert(root.clone()) {
            continue;
        }
        let core_dir = root.join(".local-vendor").join("herdr").join("core");
        let hc_binary = core_dir.join(hc_filename());
        let herdr_app_binary = root
            .join(".local-vendor")
            .join("herdr")
            .join("app")
            .join(herdr_app_filename());
        let ui_source_dir = root.join("ui").join("herdr-agy");
        if hc_binary.is_file() && herdr_app_binary.is_file() {
            return Ok(VendorHerdrPaths {
                core_dir,
                hc_binary,
                herdr_app_binary,
                ui_source_dir,
            });
        }
    }

    Err(String::from(
        "No se encontraron los binarios locales de Herdr en `.local-vendor/herdr/{core,app}`. Ejecuta desde la raíz de ARCcode.",
    ))
}

/// Removes `mods/win98` (`CC-BY-SA-3.0`) if `herdr-app` extracted or left it behind.
pub fn purge_win98_mod(herdr_home: &Path) -> Result<bool, String> {
    let win98 = herdr_home.join("mods").join("win98");
    if win98.exists() {
        fs::remove_dir_all(&win98)
            .map_err(|e| format!("No se pudo purgar {}: {e}", win98.display()))?;
        return Ok(true);
    }
    Ok(false)
}

/// Prepares an isolated `HERDR_APP_HOME` directory with zero telemetry, AGY layout/mods, and
/// pre-dismissed welcome overlay (`shared.json`).
pub fn prepare_herdr_home(
    herdr_home: &Path,
    ui_source_dir: &Path,
    bootstrap: &SessionBootstrapFile,
) -> Result<(), String> {
    fs::create_dir_all(herdr_home).map_err(|e| format!("No se pudo crear HERDR_APP_HOME: {e}"))?;

    // 1. Telemetry & auto-update suppression in settings.json.
    let settings_path = herdr_home.join("settings.json");
    let mut settings_obj = read_json_object(&settings_path);
    settings_obj.insert(String::from("telemetry"), serde_json::Value::Bool(false));
    settings_obj.insert(
        String::from("updates"),
        serde_json::Value::String(String::from("off")),
    );
    write_json_pretty(&settings_path, &serde_json::Value::Object(settings_obj))?;

    // 2. Skip first-run Herdr welcome modal and select `arccode` root layout + AGY dark default.
    let shared_path = herdr_home.join("shared.json");
    let mut shared_obj = read_json_object(&shared_path);
    shared_obj.insert(
        String::from("frame.welcomed"),
        serde_json::Value::String(String::from("finished")),
    );
    shared_obj.insert(
        String::from("layout"),
        serde_json::Value::String(String::from("arccode")),
    );
    if !shared_obj.contains_key("theme") {
        shared_obj.insert(
            String::from("theme"),
            serde_json::Value::String(String::from("arccode-dark")),
        );
    }
    write_json_pretty(&shared_path, &serde_json::Value::Object(shared_obj))?;

    // 2b. Suppress Herdr's "Updated to 0.1.21 | What changed" first-run toast.
    let update_notes_path = herdr_home.join("update-notes.json");
    let mut notes_obj = read_json_object(&update_notes_path);
    notes_obj.insert(
        String::from("last_run"),
        serde_json::Value::String(String::from("0.1.21")),
    );
    let mut presented = notes_obj
        .get("presented")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if !presented.iter().any(|v| v.as_str() == Some("0.1.21")) {
        presented.push(serde_json::Value::String(String::from("0.1.21")));
    }
    notes_obj.insert(
        String::from("presented"),
        serde_json::Value::Array(presented),
    );
    write_json_pretty(&update_notes_path, &serde_json::Value::Object(notes_obj))?;

    // 3. Sync ARCcode AGY layouts, themes, and mods if present.
    if ui_source_dir.is_dir() {
        for sub in ["layouts", "themes", "mods"] {
            let src = ui_source_dir.join(sub);
            if src.is_dir() {
                copy_dir_recursive(&src, &herdr_home.join(sub))?;
            }
        }
    }

    // 4. Write ephemeral session bootstrap JSON (contains daemon bearer token, zero API keys).
    let session_path = herdr_home.join("arccode-session.json");
    let val = serde_json::to_value(bootstrap).map_err(|e| e.to_string())?;
    write_json_pretty(&session_path, &val)?;

    // 5. Purge win98 fonts/mods cleanly.
    let _ = purge_win98_mod(herdr_home);

    Ok(())
}

/// Starts `arccode-daemon` + `herdr-core` + `herdr-app`, waits for exit, and cleans up session agents.
pub async fn launch_arccode(opts: LauncherOptions) -> Result<(), String> {
    let project_dir = opts
        .project_dir
        .clone()
        .or_else(|| env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let paths = AppPaths::resolve().map_err(|e| e.to_string())?;
    let vendor = resolve_vendor_paths(Some(&project_dir))?;

    let herdr_home = opts
        .herdr_home
        .clone()
        .or_else(|| env::var_os("ARCCODE_HERDR_HOME").map(PathBuf::from))
        .unwrap_or_else(|| paths.data_local_dir.join("herdr-app-home"));

    let session_id = generate_session_id();
    let session_token = generate_ephemeral_token();

    let mut cfg = DaemonConfig::for_production(
        project_dir.clone(),
        paths,
        session_id.clone(),
        session_token.clone(),
    );
    cfg.hc_binary = Some(vendor.hc_binary.clone());

    let mut daemon = DaemonServer::start_production(cfg).await?;
    let bootstrap = SessionBootstrapFile {
        api_url: daemon.base_url.clone(),
        session_token,
        session_id: session_id.clone(),
        project_dir: project_dir.to_string_lossy().to_string(),
    };
    prepare_herdr_home(&herdr_home, &vendor.ui_source_dir, &bootstrap)?;

    let session_path = build_session_path(&vendor.core_dir);

    // Ensure `herdr-core` server is started quietly before `herdr-app.exe`.
    let mut hc_start = Command::new(&vendor.hc_binary);
    hc_start
        .args(["server", "start", "--json"])
        .env("PATH", &session_path)
        .env("DO_NOT_TRACK", "1")
        .env("HERDR_TELEMETRY", "0");
    platform::configure_background_command(&mut hc_start);
    let _ = hc_start.output();

    let mut child: Child = Command::new(&vendor.herdr_app_binary)
        .env("PATH", &session_path)
        .env("HERDR_APP_HOME", &herdr_home)
        .env("DO_NOT_TRACK", "1")
        .env("HERDR_TELEMETRY", "0")
        .env("HERDR_APP_NO_UPDATE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("No se pudo iniciar `herdr-app`: {e}"))?;

    // Post-boot stabilization: herdr-app regenerates mods/win98 on startup; purge it promptly
    // and close frame-welcome as belt-and-suspenders if it opened on first launch.
    tokio::time::sleep(Duration::from_millis(1600)).await;
    let _ = purge_win98_mod(&herdr_home);
    let mut dismiss_welcome = Command::new(&vendor.herdr_app_binary);
    dismiss_welcome
        .args(["do", "overlay.close", "--id", "frame-welcome"])
        .env("PATH", &session_path)
        .env("HERDR_APP_HOME", &herdr_home)
        .env("DO_NOT_TRACK", "1")
        .env("HERDR_TELEMETRY", "0");
    platform::configure_background_command(&mut dismiss_welcome);
    let _ = dismiss_welcome.output();
    let _ = purge_win98_mod(&herdr_home);

    let deadline = opts
        .smoke_exit_secs
        .map(|s| Instant::now() + Duration::from_secs(s));
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if let Some(end) = deadline
                    && Instant::now() >= end
                {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
            Err(_) => break,
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // Strict `#638` cleanup: kill ONLY terminals labeled with this ARCcode session ID.
    let bridge = HerdrBridge::new(HerdrBridgeConfig {
        hc_binary: vendor.hc_binary,
        hc_session: None,
        arccode_session_id: session_id,
    });
    let _ = bridge.cleanup_session_agents();
    daemon.shutdown().await;

    let _ = fs::remove_file(herdr_home.join("arccode-session.json"));
    let _ = purge_win98_mod(&herdr_home);
    Ok(())
}

fn build_session_path(core_dir: &Path) -> OsString {
    let mut dirs = vec![core_dir.to_path_buf()];
    if let Some(existing) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&existing));
    }
    env::join_paths(dirs).unwrap_or_else(|_| OsString::from(core_dir.as_os_str()))
}

fn read_json_object(path: &Path) -> serde_json::Map<String, serde_json::Value> {
    let Ok(raw) = fs::read_to_string(path) else {
        return serde_json::Map::new();
    };
    match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    }
}

fn write_json_pretty(path: &Path, value: &serde_json::Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    fs::write(path, text).map_err(|e| format!("No se pudo escribir {}: {e}", path.display()))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst)
        .map_err(|e| format!("No se pudo crear directorio {}: {e}", dst.display()))?;
    let entries = fs::read_dir(src)
        .map_err(|e| format!("No se pudo leer directorio {}: {e}", src.display()))?;
    for entry in entries.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if from.is_file() {
            fs::copy(&from, &to).map_err(|e| {
                format!(
                    "No se pudo copiar {} a {}: {e}",
                    from.display(),
                    to.display()
                )
            })?;
        }
    }
    Ok(())
}
