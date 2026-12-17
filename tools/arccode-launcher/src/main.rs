use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

fn non_empty_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(p) = non_empty_env("USERPROFILE") {
            return p;
        }
    }
    non_empty_env("HOME").unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_arcapp_home() -> PathBuf {
    non_empty_env("ARCAPP_HOME")
        .or_else(|| non_empty_env("HERDR_APP_HOME"))
        .unwrap_or_else(|| {
            non_empty_env("XDG_CONFIG_HOME")
                .unwrap_or_else(|| home_dir().join(".config"))
                .join("arcapp")
        })
}

fn main() -> ExitCode {
    let exe = match env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("arccode: cannot resolve executable path: {e}");
            return ExitCode::from(1);
        }
    };
    let bin_dir = match exe.parent() {
        Some(d) => d,
        None => {
            eprintln!("arccode: cannot resolve executable directory");
            return ExitCode::from(1);
        }
    };
    let core_bin = bin_dir.join(if cfg!(windows) {
        "arccode-core.exe"
    } else {
        "arccode-core"
    });
    if !core_bin.is_file() {
        eprintln!("arccode: missing sibling binary at {}", core_bin.display());
        return ExitCode::from(1);
    }

    let arcapp_home = resolve_arcapp_home();
    let arccode_root = arcapp_home.join("arccode");
    let config_dir = arccode_root.join("config");
    let xdg_config = arccode_root.join("xdg-config");
    let xdg_data = arccode_root.join("xdg-data");
    let xdg_cache = arccode_root.join("xdg-cache");
    let xdg_state = arccode_root.join("xdg-state");

    for dir in [&config_dir, &xdg_config, &xdg_data, &xdg_cache, &xdg_state] {
        if let Err(e) = fs::create_dir_all(dir) {
            eprintln!("arccode: cannot create {}: {e}", dir.display());
            return ExitCode::from(1);
        }
    }

    let mut cmd = Command::new(&core_bin);
    cmd.args(env::args_os().skip(1))
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .env("OPENCODE_CONFIG_DIR", &config_dir)
        .env("XDG_CONFIG_HOME", &xdg_config)
        .env("XDG_DATA_HOME", &xdg_data)
        .env("XDG_CACHE_HOME", &xdg_cache)
        .env("XDG_STATE_HOME", &xdg_state)
        .env("DO_NOT_TRACK", "1");

    // Ensure OPENCODE_CONFIG from an outer user shell cannot leak into ArcCode.
    cmd.env_remove("OPENCODE_CONFIG");

    match cmd.status() {
        Ok(status) => {
            #[cfg(windows)]
            let code = status.code().unwrap_or(1) as u8;
            #[cfg(not(windows))]
            let code = status.code().unwrap_or(1) as u8;
            ExitCode::from(code)
        }
        Err(e) => {
            eprintln!("arccode: failed to start {}: {e}", core_bin.display());
            ExitCode::from(1)
        }
    }
}
