//! Standalone local `arccode-daemon` binary printing ephemeral localhost endpoint & exiting cleanly on Ctrl+C.

use std::env;
use std::path::PathBuf;

use arccode_daemon::launcher::SessionBootstrapFile;
use arccode_daemon::server::{DaemonConfig, DaemonServer};
use arccode_daemon::{generate_ephemeral_token, generate_session_id};
use arccode_storage::AppPaths;

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!(
            "arccode-daemon {} ({})",
            env!("CARGO_PKG_VERSION"),
            option_env!("ARCCODE_GIT_HASH").unwrap_or("dev")
        );
        return;
    }

    let project_dir = args
        .windows(2)
        .find(|w| w[0] == "--project")
        .map(|w| PathBuf::from(&w[1]))
        .or_else(|| env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));

    let paths = match AppPaths::resolve() {
        Ok(p) => p,
        Err(err) => {
            eprintln!("Error resolviendo directorios de ARCcode: {err}");
            std::process::exit(1);
        }
    };

    let session_id = generate_session_id();
    let session_token = generate_ephemeral_token();
    let cfg = DaemonConfig::for_production(
        project_dir.clone(),
        paths,
        session_id.clone(),
        session_token.clone(),
    );

    let mut srv = match DaemonServer::start_production(cfg).await {
        Ok(s) => s,
        Err(err) => {
            eprintln!("Error iniciando arccode-daemon: {err}");
            std::process::exit(1);
        }
    };

    let info = SessionBootstrapFile {
        api_url: srv.base_url.clone(),
        session_token,
        session_id,
        project_dir: project_dir.to_string_lossy().to_string(),
    };
    if let Ok(json) = serde_json::to_string(&info) {
        println!("{json}");
    }

    let _ = tokio::task::spawn_blocking(|| {
        use std::io::Read;
        let mut buf = [0u8; 16];
        while let Ok(n) = std::io::stdin().read(&mut buf) {
            if n == 0 {
                break;
            }
        }
    })
    .await;
    srv.shutdown().await;
}
