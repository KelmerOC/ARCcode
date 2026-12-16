use std::os::windows::process::CommandExt;
use std::process::Command;

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use super::{PlatformCapabilities, PlatformKind};

pub(super) fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        kind: PlatformKind::Windows,
        process_creation_flags: CREATE_NO_WINDOW,
        supports_posix_process_groups: false,
    }
}

pub(super) fn configure_background_command(cmd: &mut Command) {
    cmd.creation_flags(CREATE_NO_WINDOW);
}
