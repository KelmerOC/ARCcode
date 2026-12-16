//! OS-specific primitives isolated from domain and UI crates.

use std::process::Command;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

/// Target operating system classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformKind {
    Windows,
    MacOs,
    Linux,
    Other,
}

/// Platform process/sandbox capability summary for the current host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformCapabilities {
    /// Detected target OS family.
    pub kind: PlatformKind,
    /// Process creation flags applied to child processes (e.g. `CREATE_NO_WINDOW` on Windows).
    pub process_creation_flags: u32,
    /// Whether POSIX process groups (`setpgid`/`killpg`) are available.
    pub supports_posix_process_groups: bool,
}

/// Returns the host platform capabilities using OS-isolated adapters.
pub fn current_capabilities() -> PlatformCapabilities {
    #[cfg(windows)]
    {
        windows::capabilities()
    }
    #[cfg(unix)]
    {
        unix::capabilities()
    }
    #[cfg(not(any(windows, unix)))]
    {
        PlatformCapabilities {
            kind: PlatformKind::Other,
            process_creation_flags: 0,
            supports_posix_process_groups: false,
        }
    }
}

/// Configures a background subprocess (`CREATE_NO_WINDOW` on Windows to avoid black console flashes).
pub fn configure_background_command(cmd: &mut Command) {
    #[cfg(windows)]
    {
        windows::configure_background_command(cmd);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}
