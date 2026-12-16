use std::os::unix::process::CommandExt;
use std::process::Command;

use super::{PlatformCapabilities, PlatformKind};

pub(super) fn capabilities() -> PlatformCapabilities {
    let kind = if cfg!(target_os = "macos") {
        PlatformKind::MacOs
    } else if cfg!(target_os = "linux") {
        PlatformKind::Linux
    } else {
        PlatformKind::Other
    };

    let has_pid_type = std::mem::size_of::<libc::pid_t>() > 0;

    PlatformCapabilities {
        kind,
        process_creation_flags: 0,
        supports_posix_process_groups: has_pid_type,
    }
}

/// Places child into its own process group (`setpgid(0, 0)`) so `killpg` cleans up the entire tree.
#[allow(unsafe_code)]
pub(super) fn configure_isolated_process_group(cmd: &mut Command) {
    // SAFETY: `setpgid(0, 0)` is async-signal-safe in `pre_exec`.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setpgid(0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Sends `SIGKILL` to the negative process group (`-pgid`) to terminate all descendants.
#[allow(unsafe_code)]
pub(super) fn kill_process_group(pgid: i32) {
    if pgid > 0 {
        // SAFETY: Sending `SIGKILL` to `-pgid` kills the isolated child process group.
        unsafe {
            libc::killpg(pgid as libc::pid_t, libc::SIGKILL);
        }
    }
}
