//! Cross-platform interactive PTY (`portable-pty 0.9.0`) + VT100/ANSI screen state
//! (`alacritty_terminal 0.26.0`) with `ARCCODE_ENV=1`, atomic `content_seq`, OSC capture,
//! and OS process-tree containment (`ProcessTreeHandle`).

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Config as TermConfig;
use alacritty_terminal::vte::ansi::Processor;

#[derive(Debug, Clone, Copy)]
struct PtyDimensions {
    columns: usize,
    screen_lines: usize,
}

impl Dimensions for PtyDimensions {
    fn total_lines(&self) -> usize {
        self.screen_lines
    }

    fn screen_lines(&self) -> usize {
        self.screen_lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}
use arccode_core::UiEvent;
use arccode_core::agent_detect::OscSignal;
use arccode_core::sandbox::{SandboxPolicy, TerminalSnapshot};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::mpsc;

use crate::platform::{ProcessTreeHandle, SCRUBBED_SECRET_ENV_VARS};

#[derive(Clone)]
struct PtyEventProxy {
    title: Arc<Mutex<String>>,
    latest_osc: Arc<Mutex<Option<OscSignal>>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
}

impl EventListener for PtyEventProxy {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::Title(t) => {
                if let Ok(mut guard) = self.title.lock() {
                    *guard = t.clone();
                }
                if let Ok(mut osc) = self.latest_osc.lock() {
                    *osc = Some(OscSignal::Title { title: t });
                }
            }
            TermEvent::ResetTitle => {
                if let Ok(mut guard) = self.title.lock() {
                    guard.clear();
                }
            }
            TermEvent::PtyWrite(reply) => {
                if let Ok(mut w) = self.writer.lock() {
                    let _ = w.write_all(reply.as_bytes());
                    let _ = w.flush();
                }
            }
            _ => {}
        }
    }
}

/// Returns the platform's default interactive shell command (`cmd.exe` on Windows, `$SHELL`/`sh` on Unix).
pub fn default_interactive_shell() -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        (String::from("cmd.exe"), Vec::new())
    }
    #[cfg(not(windows))]
    {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| String::from("/bin/sh"));
        (shell, Vec::new())
    }
}

/// Active interactive PTY session backed by `portable-pty` and `alacritty_terminal`.
pub struct PtySession {
    pub pane_id: String,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Mutex<Box<dyn portable_pty::Child + Send + Sync>>,
    term: Arc<Mutex<Term<PtyEventProxy>>>,
    proxy: PtyEventProxy,
    tree_handle: ProcessTreeHandle,
    content_seq: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
}

impl PtySession {
    /// Spawns a sandboxed interactive PTY process with `ARCCODE_ENV=1`, `ARCCODE_PANE_ID`,
    /// scrubbed host API keys, and optional `UiEvent::TerminalSnapshotUpdated` streaming.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        pane_id: impl Into<String>,
        policy: &SandboxPolicy,
        program: &str,
        args: &[String],
        cols: u16,
        rows: u16,
        event_tx: Option<mpsc::Sender<UiEvent>>,
    ) -> Result<Self, String> {
        let pane_id = pane_id.into();
        let cols = cols.max(20);
        let rows = rows.max(5);

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("openpty failed: {e}"))?;

        let mut cmd = CommandBuilder::new(program);
        for arg in args {
            cmd.arg(arg);
        }
        if !policy.worktree_dir.trim().is_empty() {
            cmd.cwd(&policy.worktree_dir);
        }
        for secret_var in SCRUBBED_SECRET_ENV_VARS {
            cmd.env_remove(secret_var);
        }
        // Mandatory anti-nesting guard (`ARCCODE_ENV=1`) + pane ID + localhost proxy URL.
        cmd.env("ARCCODE_ENV", "1");
        cmd.env("ARCCODE_PANE_ID", &pane_id);
        cmd.env("TERM", "xterm-256color");
        if let Some(proxy_url) = &policy.proxy_base_url {
            cmd.env("OPENAI_BASE_URL", proxy_url);
            cmd.env("ANTHROPIC_BASE_URL", proxy_url);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("spawn_command({program}) failed: {e}"))?;
        drop(pair.slave);

        let tree_handle = ProcessTreeHandle::new()?;
        if let Some(pid) = child.process_id() {
            let _ = tree_handle.attach_pid(pid);
        }

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("pty clone_reader failed: {e}"))?;
        let writer = Arc::new(Mutex::new(
            pair.master
                .take_writer()
                .map_err(|e| format!("pty take_writer failed: {e}"))?,
        ));

        let proxy = PtyEventProxy {
            title: Arc::new(Mutex::new(String::new())),
            latest_osc: Arc::new(Mutex::new(None)),
            writer: Arc::clone(&writer),
        };
        let term_size = PtyDimensions {
            columns: usize::from(cols),
            screen_lines: usize::from(rows),
        };
        let term = Arc::new(Mutex::new(Term::new(
            TermConfig::default(),
            &term_size,
            proxy.clone(),
        )));
        let content_seq = Arc::new(AtomicU64::new(1));
        let alive = Arc::new(AtomicBool::new(true));

        let term_ref = Arc::clone(&term);
        let proxy_ref = proxy.clone();
        let seq_ref = Arc::clone(&content_seq);
        let alive_ref = Arc::clone(&alive);
        let pane_for_thread = pane_id.clone();

        std::thread::Builder::new()
            .name(format!("arccode-pty-{pane_id}"))
            .spawn(move || {
                let mut processor: Processor = Processor::new();
                let mut buf = [0u8; 4096];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let snap_opt = if let Ok(mut guard) = term_ref.lock() {
                                processor.advance(&mut *guard, &buf[..n]);
                                let seq = seq_ref.fetch_add(1, Ordering::SeqCst) + 1;
                                Some(build_snapshot(&pane_for_thread, &guard, &proxy_ref, seq))
                            } else {
                                None
                            };
                            if let (Some(tx), Some(snapshot)) = (&event_tx, snap_opt) {
                                let _ = tx.try_send(UiEvent::TerminalSnapshotUpdated { snapshot });
                            }
                        }
                        Err(_) => break,
                    }
                }
                alive_ref.store(false, Ordering::SeqCst);
                if let Some(tx) = event_tx {
                    let _ = tx.try_send(UiEvent::TerminalExited {
                        pane_id: pane_for_thread,
                        exit_code: 0,
                    });
                }
            })
            .map_err(|e| format!("spawn pty reader thread failed: {e}"))?;

        Ok(Self {
            pane_id,
            master: Mutex::new(pair.master),
            writer,
            child: Mutex::new(child),
            term,
            proxy,
            tree_handle,
            content_seq,
            alive,
        })
    }

    /// Writes raw UTF-8/VT input bytes directly to the PTY child (strict pass-through).
    pub fn write_input(&self, bytes: &[u8]) -> Result<(), String> {
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| String::from("writer lock"))?;
        guard
            .write_all(bytes)
            .and_then(|_| guard.flush())
            .map_err(|e| format!("pty write failed: {e}"))
    }

    /// Resizes both the OS PTY and the `alacritty_terminal` grid.
    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        let cols = cols.max(20);
        let rows = rows.max(5);
        if let Ok(master) = self.master.lock() {
            let _ = master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
        if let Ok(mut term) = self.term.lock() {
            term.resize(PtyDimensions {
                columns: usize::from(cols),
                screen_lines: usize::from(rows),
            });
        }
        self.content_seq.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    /// Returns the monotonic `content_seq` used by `IdleScreenScanSkipInput`.
    pub fn content_seq(&self) -> u64 {
        self.content_seq.load(Ordering::SeqCst)
    }

    /// Returns `true` while the PTY reader stream is active.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Returns the child OS PID if known.
    pub fn child_pid(&self) -> Option<u32> {
        self.child.lock().ok().and_then(|c| c.process_id())
    }

    /// Returns the latest parsed OSC signal (if any).
    pub fn latest_osc_signal(&self) -> Option<OscSignal> {
        self.proxy.latest_osc.lock().ok().and_then(|g| g.clone())
    }

    /// Captures a lightweight immutable [`TerminalSnapshot`] of the current VT100 screen.
    pub fn snapshot(&self) -> TerminalSnapshot {
        let seq = self.content_seq();
        if let Ok(guard) = self.term.lock() {
            build_snapshot(&self.pane_id, &guard, &self.proxy, seq)
        } else {
            TerminalSnapshot {
                pane_id: self.pane_id.clone(),
                cols: 80,
                rows: 24,
                lines: Vec::new(),
                cursor_col: 0,
                cursor_row: 0,
                title: String::new(),
                content_seq: seq,
                arccode_env_active: true,
            }
        }
    }

    /// Terminates the PTY child and its entire process tree immediately (Emergency Stop).
    pub fn kill(&self) {
        self.alive.store(false, Ordering::SeqCst);
        self.tree_handle.kill_tree();
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.kill();
    }
}

fn build_snapshot(
    pane_id: &str,
    term: &Term<PtyEventProxy>,
    proxy: &PtyEventProxy,
    content_seq: u64,
) -> TerminalSnapshot {
    let cols = term.columns();
    let rows = term.screen_lines();
    let grid = term.grid();
    let mut lines = Vec::with_capacity(rows);

    for row_idx in 0..rows {
        let line = Line(row_idx as i32);
        let mut row_str = String::with_capacity(cols);
        for col_idx in 0..cols {
            let cell = &grid[line][Column(col_idx)];
            row_str.push(cell.c);
        }
        lines.push(row_str.trim_end().to_string());
    }

    let cursor_pt = term.renderable_content().cursor.point;
    let cursor_row = u16::try_from(cursor_pt.line.0.max(0)).unwrap_or(0);
    let cursor_col = u16::try_from(cursor_pt.column.0).unwrap_or(0);
    let title = proxy.title.lock().map(|g| g.clone()).unwrap_or_default();

    TerminalSnapshot {
        pane_id: pane_id.to_string(),
        cols: u16::try_from(cols).unwrap_or(80),
        rows: u16::try_from(rows).unwrap_or(24),
        lines,
        cursor_col,
        cursor_row,
        title,
        content_seq,
        arccode_env_active: true,
    }
}
