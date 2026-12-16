//! macOS Seatbelt (`sandbox-exec -f profile.sb`) profile generator (`ADR-007`).

use arccode_core::sandbox::SandboxPolicy;

/// Generates a Seatbelt `.sb` profile denying `~/.ssh`, `~/.aws`, and browser credential stores
/// while granting narrow RW strictly to the agent's worktree and optional CLI OAuth session path.
pub fn render_seatbelt_profile(policy: &SandboxPolicy, home_dir: Option<&str>) -> String {
    let mut lines = vec![String::from("(version 1)"), String::from("(allow default)")];

    if let Some(home) = home_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let clean_home = home.trim_end_matches('/');
        lines.push(format!(
            "(deny file-read* file-write* (subpath \"{clean_home}/.ssh\"))"
        ));
        lines.push(format!(
            "(deny file-read* file-write* (subpath \"{clean_home}/.aws\"))"
        ));
        lines.push(format!(
            "(deny file-read* file-write* (subpath \"{clean_home}/Library/Application Support/Google/Chrome\"))"
        ));
    }

    if !policy.worktree_dir.trim().is_empty() {
        let wt = policy.worktree_dir.trim();
        lines.push(format!("(allow file-read* file-write* (subpath \"{wt}\"))"));
    }

    for oauth_path in &policy.oauth_rw_paths {
        let clean = oauth_path.trim();
        if !clean.is_empty() {
            lines.push(format!(
                "(allow file-read* file-write* (subpath \"{clean}\"))"
            ));
        }
    }

    lines.join("\n")
}
