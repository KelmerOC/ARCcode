//! Linux `bwrap` + Landlock LSM sandbox helpers (`ADR-007`).

use arccode_core::sandbox::SandboxPolicy;

/// Builds `bubblewrap` (`bwrap`) CLI arguments isolating `$HOME` with `--tmpfs`,
/// denying `~/.ssh` and `~/.aws`, and binding only the worktree + narrow OAuth session path.
pub fn build_bwrap_args(
    policy: &SandboxPolicy,
    program: &str,
    args: &[String],
    home_dir: Option<&str>,
) -> Vec<String> {
    let mut out = vec![
        String::from("--unshare-user-try"),
        String::from("--die-with-parent"),
        String::from("--share-net"),
    ];

    if let Some(home) = home_dir.map(str::trim).filter(|s| !s.is_empty()) {
        out.push(String::from("--tmpfs"));
        out.push(home.to_string());
    }

    if !policy.worktree_dir.trim().is_empty() {
        out.push(String::from("--bind"));
        out.push(policy.worktree_dir.clone());
        out.push(policy.worktree_dir.clone());
    }

    for oauth in &policy.oauth_rw_paths {
        let clean = oauth.trim();
        if !clean.is_empty() {
            out.push(String::from("--bind"));
            out.push(clean.to_string());
            out.push(clean.to_string());
        }
    }

    out.push(String::from("--"));
    out.push(program.to_string());
    out.extend(args.iter().cloned());
    out
}

/// Checks Landlock ABI availability on Linux hosts (`ENOSYS` / `-1` on non-Linux or older kernels).
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub fn landlock_abi_version() -> Option<i32> {
    // `SYS_landlock_create_ruleset = 444` with `LANDLOCK_CREATE_RULESET_VERSION = 1`.
    const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1 << 0;
    // SAFETY: Querying Landlock ABI version passes null pointers and flag bit 0 per Linux UAPI.
    let ver = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            std::ptr::null::<libc::c_void>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    if ver > 0 { Some(ver as i32) } else { None }
}

/// Non-Linux stub returning `None`.
#[cfg(not(target_os = "linux"))]
pub fn landlock_abi_version() -> Option<i32> {
    None
}
