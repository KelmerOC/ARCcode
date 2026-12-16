use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr;

use arccode_core::sandbox::SandboxProfile;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
};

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

/// Windows Job Object configured with `KILL_ON_JOB_CLOSE` so entire child trees
/// (PTY shells, external CLIs, compilers) are terminated atomically on Emergency Stop or drop.
#[derive(Debug)]
pub struct WindowsJobObject {
    handle: HANDLE,
}

// SAFETY: Windows Job Object handles are kernel objects safe to pass across threads
// and terminated/closed once under synchronized ownership.
#[allow(unsafe_code)]
unsafe impl Send for WindowsJobObject {}
#[allow(unsafe_code)]
unsafe impl Sync for WindowsJobObject {}

impl WindowsJobObject {
    /// Creates an anonymous Windows Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    #[allow(unsafe_code)]
    pub fn new() -> Result<Self, String> {
        // SAFETY: Null security attributes and null name create a private anonymous job object.
        let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if handle.is_null() {
            return Err(format!(
                "CreateJobObjectW failed: {}",
                std::io::Error::last_os_error()
            ));
        }

        // SAFETY: `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` is POD zero-initialized before setting LimitFlags.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        // SAFETY: `handle` is valid and `info` matches `JobObjectExtendedLimitInformation`.
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast::<c_void>(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            // SAFETY: Close valid job handle on failure.
            unsafe { CloseHandle(handle) };
            return Err(format!("SetInformationJobObject failed: {err}"));
        }

        Ok(Self { handle })
    }

    /// Assigns an existing process ID into this Job Object.
    #[allow(unsafe_code)]
    pub fn assign_pid(&self, pid: u32) -> Result<(), String> {
        // SAFETY: Request minimum quota + terminate rights for the child PID.
        let proc_handle = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
        if proc_handle.is_null() {
            return Err(format!(
                "OpenProcess({pid}) failed: {}",
                std::io::Error::last_os_error()
            ));
        }

        // SAFETY: Both `self.handle` and `proc_handle` are valid kernel handles.
        let assigned = unsafe { AssignProcessToJobObject(self.handle, proc_handle) };
        let err = std::io::Error::last_os_error();
        // SAFETY: Close the temporary process handle immediately after assignment.
        unsafe { CloseHandle(proc_handle) };

        if assigned == 0 {
            return Err(format!("AssignProcessToJobObject({pid}) failed: {err}"));
        }
        Ok(())
    }

    /// Terminates every process in the job tree immediately.
    #[allow(unsafe_code)]
    pub fn terminate_all(&self) {
        if !self.handle.is_null() {
            // SAFETY: `self.handle` is a valid job handle.
            unsafe {
                TerminateJobObject(self.handle, 1);
            }
        }
    }
}

impl Drop for WindowsJobObject {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: Terminate and close owned kernel handle on drop.
            unsafe {
                TerminateJobObject(self.handle, 1);
                CloseHandle(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

/// Summary of active Windows sandbox protections applied for a `SandboxProfile`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsSandboxDescriptor {
    pub creation_flags: u32,
    pub job_object_kill_on_close: bool,
    pub restricted_token_enabled: bool,
    pub app_container_enabled: bool,
}

/// Returns the Windows sandbox profile configuration (`CompatibleDefault` vs `StrictAppContainer`).
pub fn descriptor_for_profile(profile: SandboxProfile) -> WindowsSandboxDescriptor {
    WindowsSandboxDescriptor {
        creation_flags: CREATE_NO_WINDOW,
        job_object_kill_on_close: true,
        restricted_token_enabled: true,
        app_container_enabled: profile == SandboxProfile::StrictAppContainer,
    }
}
