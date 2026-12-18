use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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

fn fnv1a_hex(data: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn local_token_target(arcapp_home: &Path) -> String {
    let canonical = arcapp_home.to_string_lossy().to_ascii_lowercase();
    let scope = fnv1a_hex(canonical.as_bytes());
    format!("ARCapp/ArcCode/{scope}/router/local-token")
}

#[cfg(windows)]
fn read_win32_credential(target: &str) -> Option<String> {
    use core::ffi::c_void;

    #[repr(C)]
    struct FILETIME {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    #[repr(C)]
    struct CREDENTIALW {
        flags: u32,
        cred_type: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written: FILETIME,
        credential_blob_size: u32,
        credential_blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn CredReadW(
            target_name: *const u16,
            cred_type: u32,
            flags: u32,
            credential: *mut *mut CREDENTIALW,
        ) -> i32;
        fn CredFree(buffer: *const c_void);
    }

    const CRED_TYPE_GENERIC: u32 = 1;
    let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut ptr: *mut CREDENTIALW = std::ptr::null_mut();
    let ok = unsafe { CredReadW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) };
    if ok == 0 || ptr.is_null() {
        return None;
    }
    let out = unsafe {
        let cred = &*ptr;
        if cred.credential_blob.is_null() || cred.credential_blob_size == 0 {
            None
        } else {
            let bytes = std::slice::from_raw_parts(
                cred.credential_blob,
                cred.credential_blob_size as usize,
            );
            String::from_utf8(bytes.to_vec()).ok()
        }
    };
    unsafe { CredFree(ptr as *const c_void) };
    out.filter(|s| !s.trim().is_empty())
}

#[cfg(not(windows))]
fn read_win32_credential(_target: &str) -> Option<String> {
    None
}

fn parse_runtime_port(runtime_file: &Path) -> Option<u16> {
    let text = fs::read_to_string(runtime_file).ok()?;
    let key_pos = text.find("\"port\"")?;
    let after_key = &text[key_pos + "\"port\"".len()..];
    let colon = after_key.find(':')?;
    let digits: String = after_key[colon + 1..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<u16>().ok()
}

fn router_base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn http_status_is_200(resp: &str) -> bool {
    let Some(status_line) = resp.lines().next() else {
        return false;
    };
    let mut parts = status_line.split_whitespace();
    let proto = parts.next().unwrap_or("");
    let code = parts.next().unwrap_or("");
    proto.starts_with("HTTP/") && code == "200"
}

fn http_get_local(port: u16, path: &str, bearer_token: Option<&str>) -> Option<String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(250)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let auth_header = bearer_token
        .filter(|t| !t.trim().is_empty())
        .map(|t| format!("Authorization: Bearer {}\r\n", t.trim()))
        .unwrap_or_default();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth_header}Connection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::with_capacity(512);
    let _ = stream.take(4096).read_to_end(&mut buf);
    if buf.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn health_check(port: u16) -> bool {
    http_get_local(port, "/api/v1/health", None)
        .is_some_and(|resp| http_status_is_200(&resp) && resp.contains("\"ok\""))
}

fn auth_check(port: u16, token: &str) -> bool {
    http_get_local(port, "/api/v1/usage", Some(token))
        .is_some_and(|resp| http_status_is_200(&resp))
}

fn router_ready(port: u16, token: &str) -> bool {
    health_check(port) && auth_check(port, token)
}

fn ensure_router_running(bin_dir: &Path, arcapp_home: &Path) -> Option<(String, String)> {
    let router_bin = bin_dir.join(if cfg!(windows) {
        "arccode-router.exe"
    } else {
        "arccode-router"
    });
    if !router_bin.is_file() {
        return None;
    }

    let router_dir = arcapp_home.join("arccode").join("router");
    let runtime_file = router_dir.join("runtime.json");
    let token_target = local_token_target(arcapp_home);

    if let Some(port) = parse_runtime_port(&runtime_file)
        && let Some(token) = read_win32_credential(&token_target)
        && router_ready(port, &token)
    {
        return Some((router_base_url(port), token));
    }

    let mut cmd = Command::new(&router_bin);
    cmd.arg("serve")
        .env("ARCAPP_HOME", arcapp_home)
        .env("HERDR_APP_HOME", arcapp_home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    if let Err(err) = cmd.spawn() {
        eprintln!("arccode: no se pudo iniciar arccode-router en segundo plano: {err}");
        return None;
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(port) = parse_runtime_port(&runtime_file)
            && let Some(token) = read_win32_credential(&token_target)
            && router_ready(port, &token)
        {
            return Some((router_base_url(port), token));
        }
        thread::sleep(Duration::from_millis(60));
    }

    eprintln!("arccode: arccode-router tardo demasiado en responder; continuando sin enrutador.");
    None
}

fn should_skip_router_bootstrap(args: &[std::ffi::OsString]) -> bool {
    matches!(
        args.first().and_then(|s| s.to_str()),
        Some("--version" | "-v" | "version" | "--help" | "-h")
    )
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

    let mut pass_args: Vec<std::ffi::OsString> = env::args_os().skip(1).collect();
    let open_catalog_on_start = matches!(
        pass_args.first().and_then(|s| s.to_str()).map(|s| s.to_ascii_lowercase()).as_deref(),
        Some("catalog" | "catalogo")
    );
    if open_catalog_on_start {
        pass_args.remove(0);
    }
    let router_env = if should_skip_router_bootstrap(&pass_args) {
        None
    } else {
        ensure_router_running(bin_dir, &arcapp_home)
    };

    let mut cmd = Command::new(&core_bin);
    cmd.args(&pass_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .env("OPENCODE_CONFIG_DIR", &config_dir)
        .env("XDG_CONFIG_HOME", &xdg_config)
        .env("XDG_DATA_HOME", &xdg_data)
        .env("XDG_CACHE_HOME", &xdg_cache)
        .env("XDG_STATE_HOME", &xdg_state)
        .env("DO_NOT_TRACK", "1");

    if open_catalog_on_start {
        cmd.env("ARCCODE_OPEN_CATALOG", "1");
    }

    if let Some((router_url, router_token)) = router_env {
        cmd.env("ARCCODE_ROUTER_URL", router_url)
            .env("ARCCODE_ROUTER_TOKEN", router_token);
    }

    // Ensure OPENCODE_CONFIG from an outer user shell cannot leak into ArcCode.
    cmd.env_remove("OPENCODE_CONFIG");

    match cmd.status() {
        Ok(status) => {
            let code = status.code().unwrap_or(1) as u8;
            ExitCode::from(code)
        }
        Err(e) => {
            eprintln!("arccode: failed to start {}: {e}", core_bin.display());
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_base_url_omits_v1_suffix_for_api_routes() {
        let url = router_base_url(18765);
        assert_eq!(url, "http://127.0.0.1:18765");
        assert!(!url.ends_with("/v1"));
        assert_eq!(format!("{url}/api/v1/providers"), "http://127.0.0.1:18765/api/v1/providers");
    }

    #[test]
    fn http_status_is_200_detects_ok_and_rejects_errors() {
        assert!(http_status_is_200("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\r\n{\"ok\":true}"));
        assert!(http_status_is_200("HTTP/1.0 200\r\n\r\n"));
        assert!(!http_status_is_200("HTTP/1.1 401 Unauthorized\r\n\r\n"));
        assert!(!http_status_is_200("HTTP/1.1 404 Not Found\r\n\r\n"));
        assert!(!http_status_is_200(""));
    }
}
