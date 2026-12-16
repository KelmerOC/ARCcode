//! Safe subprocess execution with Windows `CREATE_NO_WINDOW` (`0x08000000`),
//! Secret Redactor sanitization, and Head+Tail output trimming.

use std::path::{Path, PathBuf};
use std::process::Command;

use arccode_core::context_trim::{HeadTailPolicy, TrimResult, trim_head_tail};
use arccode_storage::{AppPaths, write_truncated_output};

use crate::platform;
use crate::secret_redactor::SecretRedactor;

/// Output returned by [`run_safe_command`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeCommandOutput {
    pub exit_code: i32,
    pub trimmed: TrimResult,
    pub redacted_full_log_path: Option<PathBuf>,
}

/// Runs a subprocess in Safe Mode without console window flashes (`CREATE_NO_WINDOW` on Windows),
/// redacts secrets, and persists any long logs strictly inside `cache_dir/truncated_outputs/`.
pub fn run_safe_command(
    paths: &AppPaths,
    redactor: &SecretRedactor,
    run_id: &str,
    program: &str,
    args: &[&str],
    working_dir: &Path,
) -> Result<SafeCommandOutput, std::io::Error> {
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(working_dir);
    platform::configure_background_command(&mut cmd);

    let output = cmd.output()?;
    let exit_code = output.status.code().unwrap_or(-1);

    let mut combined = String::new();
    if !output.stdout.is_empty() {
        combined.push_str(&String::from_utf8_lossy(&output.stdout));
    }
    if !output.stderr.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&String::from_utf8_lossy(&output.stderr));
    }

    let redacted = redactor.redact(&combined);
    let policy = HeadTailPolicy::default();
    let line_count = redacted.lines().count();

    let (redacted_full_log_path, pointer_str) = if line_count > policy.max_lines {
        let log_path = write_truncated_output(paths, run_id, &redacted).ok();
        let ptr = log_path.as_ref().map(|p| p.to_string_lossy().into_owned());
        (log_path, ptr)
    } else {
        (None, None)
    };

    let trimmed = trim_head_tail(&redacted, &policy, pointer_str.as_deref());
    Ok(SafeCommandOutput {
        exit_code,
        trimmed,
        redacted_full_log_path,
    })
}
