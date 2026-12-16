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
