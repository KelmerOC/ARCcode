//! Phase 6D: Real Windows OS-level process-tree isolation using Win32 Job Objects via direct
//! `kernel32` FFI (zero external crates, zero `AppContainer`).
//!
//! All `unsafe` FFI calls are encapsulated inside `WinJobHandle` (RAII), which automatically
//! closes the kernel handle in `Drop` and triggers `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.

#![cfg(windows)]
#![allow(dead_code, non_camel_case_types)]

use crate::policy::{
    CommandDecision, IsolationCapabilities, OsIsolator, PolicyGuard, PreparedCommand, is_within,
    normalize_path,
};
use core::ffi::c_void;
use std::collections::BTreeMap;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::ptr;

/// Win32 `JobObjectExtendedLimitInformation` class ID (`JOBOBJECTINFOCLASS = 9`).
pub const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
/// Win32 `JOB_OBJECT_LIMIT_JOB_MEMORY` flag (`0x0000_0200`).
pub const JOB_OBJECT_LIMIT_JOB_MEMORY: u32 = 0x0000_0200;
/// Win32 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` flag (`0x0000_2000`).
pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
/// Win32 process creation flag to prevent console window flashes.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Exact Win32 `JOBOBJECT_BASIC_LIMIT_INFORMATION` layout (`winnt.h`: 64 bytes on x64).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct JOBOBJECT_BASIC_LIMIT_INFORMATION {
    pub per_process_user_time_limit: i64,
    pub per_job_user_time_limit: i64,
    pub limit_flags: u32,
    pub minimum_working_set_size: usize,
    pub maximum_working_set_size: usize,
    pub active_process_limit: u32,
    pub affinity: usize,
    pub priority_class: u32,
    pub scheduling_class: u32,
}

/// Exact Win32 `IO_COUNTERS` layout (`winnt.h`: 48 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct IO_COUNTERS {
    pub read_operation_count: u64,
    pub write_operation_count: u64,
    pub other_operation_count: u64,
    pub read_transfer_count: u64,
    pub write_transfer_count: u64,
    pub other_transfer_count: u64,
}

/// Exact Win32 `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` layout (`winnt.h`: 144 bytes on x64).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
    pub basic_limit_information: JOBOBJECT_BASIC_LIMIT_INFORMATION,
    pub io_info: IO_COUNTERS,
    pub process_memory_limit: usize,
    pub job_memory_limit: usize,
    pub peak_process_memory_used: usize,
    pub peak_job_memory_used: usize,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(lp_job_attributes: *mut c_void, lp_name: *const u16) -> *mut c_void;
    fn SetInformationJobObject(
        h_job: *mut c_void,
        job_object_information_class: u32,
        lp_job_object_information: *const c_void,
        cb_job_object_information_length: u32,
    ) -> i32;
    fn AssignProcessToJobObject(h_job: *mut c_void, h_process: *mut c_void) -> i32;
    fn TerminateJobObject(h_job: *mut c_void, u_exit_code: u32) -> i32;
    fn CloseHandle(h_object: *mut c_void) -> i32;
    fn GetLastError() -> u32;
}

/// RAII wrapper around a Win32 Job Object kernel handle.
///
/// Dropping `WinJobHandle` closes the handle via `CloseHandle`, which automatically terminates
/// every process assigned to the job because `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` is always set.
///
/// Intentionally `!Send` and `!Sync` (contains a raw Win32 `HANDLE`): `IsolatedChild` stays owned
/// exclusively inside its dedicated blocking thread, while Emergency Stop cancellation is signaled
/// from other threads via a thread-safe `Arc<AtomicBool>`.
#[derive(Debug)]
pub struct WinJobHandle {
    raw: *mut c_void,
}

impl WinJobHandle {
    /// Creates an anonymous Win32 Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
    /// and optional `JOB_OBJECT_LIMIT_JOB_MEMORY` when `memory_limit_bytes` is `Some(bytes)`.
    pub fn create(memory_limit_bytes: Option<usize>) -> Result<Self, String> {
        if let Some(0) = memory_limit_bytes {
            return Err("memory_limit_bytes debe ser mayor que 0.".to_owned());
        }

        // SAFETY: Passing NULL security attributes and NULL name creates an anonymous Job Object
        // owned by the current process. Returns NULL on failure.
        let raw = unsafe { CreateJobObjectW(ptr::null_mut(), ptr::null()) };
        if raw.is_null() {
            let err = unsafe { GetLastError() };
            return Err(format!("CreateJobObjectW fallo (codigo Win32 {err})."));
        }

        // Wrap immediately in RAII so any subsequent error automatically closes the handle.
        let handle = Self { raw };

        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        let mut flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Some(limit_bytes) = memory_limit_bytes {
            flags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
            info.job_memory_limit = limit_bytes;
        }
        info.basic_limit_information.limit_flags = flags;

        // SAFETY: `info` has exact `#[repr(C)]` Win32 layout matching
        // `JobObjectExtendedLimitInformation` (class 9) and lives for the full duration of the call.
        let ok = unsafe {
            SetInformationJobObject(
                handle.raw,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!(
                "SetInformationJobObject fallo al configurar el Job Object (codigo Win32 {err})."
            ));
        }

        Ok(handle)
    }

    /// Assigns an existing `std::process::Child` process to this Job Object.
    pub fn assign_child(&self, child: &Child) -> Result<(), String> {
        let proc_handle = child.as_raw_handle() as *mut c_void;
        if proc_handle.is_null() {
            return Err("El handle del proceso hijo es nulo.".to_owned());
        }
        // SAFETY: Both `self.raw` (valid Job handle) and `proc_handle` (borrowed live Child
        // process handle) remain valid for the duration of the FFI call.
        let ok = unsafe { AssignProcessToJobObject(self.raw, proc_handle) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!(
                "AssignProcessToJobObject fallo (codigo Win32 {err})."
            ));
        }
        Ok(())
    }

    /// Terminates every process in the Job Object tree immediately (Emergency Stop).
    pub fn terminate(&self, exit_code: u32) -> Result<(), String> {
        // SAFETY: `self.raw` is a valid owned Job Object handle.
        let ok = unsafe { TerminateJobObject(self.raw, exit_code) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!("TerminateJobObject fallo (codigo Win32 {err})."));
        }
        Ok(())
    }
}

impl Drop for WinJobHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `self.raw` is exclusively owned by `WinJobHandle` and closed exactly once.
            unsafe {
                let _ = CloseHandle(self.raw);
            }
            self.raw = ptr::null_mut();
        }
    }
}

/// A spawned child process attached to a dedicated `WinJobHandle`.
///
/// Calling `terminate()` kills the entire process tree immediately, and dropping `IsolatedChild`
/// closes the Job handle so `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` cleans up any descendants.
#[derive(Debug)]
pub struct IsolatedChild {
    job: WinJobHandle,
    child: Child,
}

impl IsolatedChild {
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn job(&self) -> &WinJobHandle {
        &self.job
    }

    pub fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    pub fn terminate(&self, exit_code: u32) -> Result<(), String> {
        self.job.terminate(exit_code)
    }

    pub fn wait(&mut self) -> std::io::Result<ExitStatus> {
        self.child.wait()
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }
}

/// Real Windows OS-level isolator backed by `PolicyGuard` + Win32 Job Objects.
///
/// Enforces that every prepared `worktree_root` resides inside `guard.allowed_root()`, applies
/// full command/path policy validation, and attaches spawned processes to a Job Object with
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (and optional `JOB_OBJECT_LIMIT_JOB_MEMORY`) using
/// `CREATE_NO_WINDOW`.
#[derive(Clone, Debug)]
pub struct WindowsJobObjectIsolator {
    guard: PolicyGuard,
}

impl WindowsJobObjectIsolator {
    pub fn new(guard: PolicyGuard) -> Self {
        Self { guard }
    }

    pub fn guard(&self) -> &PolicyGuard {
        &self.guard
    }

    /// Spawns a previously prepared command inside a fresh Win32 Job Object.
    ///
    /// - When `memory_limit_bytes` is `None`, applies only `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    /// - When `memory_limit_bytes` is `Some(bytes)`, also enforces `JOB_OBJECT_LIMIT_JOB_MEMORY`.
    /// - Always spawns directly with `Command::new` (zero shell) and `CREATE_NO_WINDOW`.
    /// - If `AssignProcessToJobObject` fails, immediately kills the child process so no orphan
    ///   process escapes isolation.
    pub fn spawn_isolated(
        &self,
        prepared: &PreparedCommand,
        memory_limit_bytes: Option<usize>,
    ) -> Result<IsolatedChild, String> {
        self.spawn_isolated_with_stdio(prepared, memory_limit_bytes, false)
    }

    /// Spawns a previously prepared command inside a fresh Win32 Job Object with `Stdio::null()`
    /// for stdin and `Stdio::piped()` for stdout and stderr (preserving `CREATE_NO_WINDOW`), so
    /// callers can stream bounded, redacted output while polling for timeout or Emergency Stop.
    pub fn spawn_isolated_piped(
        &self,
        prepared: &PreparedCommand,
        memory_limit_bytes: Option<usize>,
    ) -> Result<IsolatedChild, String> {
        self.spawn_isolated_with_stdio(prepared, memory_limit_bytes, true)
    }

    fn spawn_isolated_with_stdio(
        &self,
        prepared: &PreparedCommand,
        memory_limit_bytes: Option<usize>,
        piped_stdio: bool,
    ) -> Result<IsolatedChild, String> {
        if prepared.decision.is_denied() {
            return Err(
                "[command_denied] No se puede lanzar un comando denegado por politica.".to_owned(),
            );
        }
        let dir_raw = prepared.current_dir.to_string_lossy();
        let norm_dir = normalize_path(&dir_raw)?;
        if !is_within(&norm_dir, self.guard.allowed_root()) {
            return Err(format!(
                "[outside_allowed_root] current_dir '{}' esta fuera de '{}'.",
                norm_dir,
                self.guard.allowed_root()
            ));
        }

        let job = WinJobHandle::create(memory_limit_bytes)?;

        let mut cmd = Command::new(&prepared.program);
        cmd.args(&prepared.args);
        cmd.current_dir(&prepared.current_dir);
        for (k, v) in &prepared.env_overrides {
            cmd.env(k, v);
        }
        if piped_stdio {
            cmd.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
        }
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "No se pudo lanzar el proceso aislado '{}': {e}",
                prepared.program
            )
        })?;

        if let Err(assign_err) = job.assign_child(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(assign_err);
        }

        Ok(IsolatedChild { job, child })
    }
}

impl OsIsolator for WindowsJobObjectIsolator {
    fn name(&self) -> &'static str {
        "windows-job-object"
    }

    fn check_capabilities(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            path_policy: true,
            command_policy: true,
            process_tree_kill: true,
            memory_limit: true,
            cpu_limit: false,
            network_isolation: false,
        }
    }

    fn prepare_command(
        &self,
        worktree_root: &Path,
        program: &str,
        args: &[String],
    ) -> Result<PreparedCommand, String> {
        let wt_guard = PolicyGuard::new(worktree_root, self.guard.permission_mode().clone())?;
        if !is_within(wt_guard.allowed_root(), self.guard.allowed_root()) {
            return Err(format!(
                "[outside_allowed_root] El worktree '{}' esta fuera de la raiz autorizada '{}'.",
                wt_guard.allowed_root(),
                self.guard.allowed_root()
            ));
        }

        let decision = wt_guard.validate_command(program, args);
        if let CommandDecision::Deny { reason, rule } = decision {
            return Err(format!("[{rule}] {reason}"));
        }

        Ok(PreparedCommand {
            program: program.trim().to_owned(),
            args: args.to_vec(),
            current_dir: worktree_root.to_path_buf(),
            normalized_worktree_root: wt_guard.allowed_root().to_owned(),
            isolator: self.name().to_owned(),
            decision,
            env_overrides: BTreeMap::new(),
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::packs::PermissionMode;
    use std::fs;
    use std::time::Instant;
    use uuid::Uuid;

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn win32_job_extended_limit_struct_size_is_144_bytes_on_x64() {
        assert_eq!(std::mem::size_of::<JOBOBJECT_BASIC_LIMIT_INFORMATION>(), 64);
        assert_eq!(std::mem::size_of::<IO_COUNTERS>(), 48);
        assert_eq!(
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
            144
        );
    }

    #[test]
    fn windows_job_object_isolator_spawns_assigns_and_terminates_process_tree() {
        let worktree = std::env::temp_dir().join(format!(
            "arccode-win-job-test-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&worktree).unwrap();

        let guard = PolicyGuard::new(&worktree, PermissionMode::Auto).unwrap();
        let isolator = WindowsJobObjectIsolator::new(guard);
        assert_eq!(isolator.name(), "windows-job-object");

        let caps = isolator.check_capabilities();
        assert!(caps.path_policy);
        assert!(caps.command_policy);
        assert!(caps.process_tree_kill);
        assert!(caps.memory_limit);
        assert!(!caps.cpu_limit);
        assert!(!caps.network_isolation);

        // Verify `SetInformationJobObject` with explicit `JOB_OBJECT_LIMIT_JOB_MEMORY` succeeds.
        let mem_job = WinJobHandle::create(Some(256 * 1024 * 1024))
            .expect("WinJobHandle with JOB_MEMORY should succeed without Win32 errors");
        drop(mem_job);

        // Launch a shell-less innocuous process that stays alive for ~14 seconds so
        // `AssignProcessToJobObject` has zero race and `terminate()` proves instant stop.
        let args: Vec<String> = ["-n", "15", "127.0.0.1"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let prepared = isolator
            .prepare_command(&worktree, "ping.exe", &args)
            .expect("ping.exe inside worktree should be prepared cleanly");
        assert!(prepared.decision.is_allowed());
        assert_eq!(prepared.isolator, "windows-job-object");

        let started = Instant::now();
        let mut isolated = isolator
            .spawn_isolated(&prepared, None)
            .expect("spawn_isolated should create Job Object and assign ping.exe");

        assert!(
            isolated.try_wait().unwrap().is_none(),
            "ping.exe should still be alive before terminate()"
        );

        isolated
            .terminate(42)
            .expect("TerminateJobObject should terminate the assigned process immediately");

        let status = isolated.wait().expect("waiting terminated child");
        assert_eq!(status.code(), Some(42));
        assert!(
            started.elapsed().as_secs() < 10,
            "terminate() must stop ping.exe promptly instead of waiting 15 pings"
        );

        let _ = fs::remove_dir_all(&worktree);
    }
}
