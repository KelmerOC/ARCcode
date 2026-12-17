//! Single-command Windows/cross-platform launcher starting `arccode-daemon`, `herdr-core`, and `herdr-app` AGY UI.

use std::env;
use std::path::PathBuf;

use arccode_daemon::launcher::{LauncherOptions, launch_arccode};

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!(
            "arccode-launcher {} ({})",
            env!("CARGO_PKG_VERSION"),
            option_env!("ARCCODE_GIT_HASH").unwrap_or("dev")
        );
        return;
    }

    let mut opts = LauncherOptions::default();
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--project" if i + 1 < args.len() => {
                opts.project_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--herdr-home" if i + 1 < args.len() => {
                opts.herdr_home = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--smoke-exit-secs" if i + 1 < args.len() => {
                opts.smoke_exit_secs = args[i + 1].parse::<u64>().ok();
                i += 2;
            }
            _ => i += 1,
        }
    }

    if let Err(err) = launch_arccode(opts).await {
        eprintln!("Error ejecutando ARCcode: {err}");
        std::process::exit(1);
    }
}
