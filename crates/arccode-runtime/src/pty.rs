//! Cross-platform interactive PTY (`portable-pty 0.9.0`) + VT100/ANSI screen state
//! (`alacritty_terminal 0.26.0`) with `ARCCODE_ENV=1`, atomic `content_seq`, OSC capture,
//! and OS process-tree containment (`ProcessTreeHandle`).

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc as std_mpsc};
use std::time::Duration;

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};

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
use arccode_core::sandbox::{
    SandboxPolicy, TerminalCellSpan, TerminalColor, TerminalSnapshot, TerminalStyledRow,
};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{Notify, mpsc};

use crate::platform::{ProcessTreeHandle, SCRUBBED_SECRET_ENV_VARS};

#[derive(Clone)]
struct PtyEventProxy {
    title: Arc<Mutex<String>>,
    latest_osc: Arc<Mutex<Option<OscSignal>>>,
    input_tx: std_mpsc::Sender<Vec<u8>>,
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
                let _ = self.input_tx.send(reply.into_bytes());
            }
            _ => {}
        }
    }
}

/// Maps an `alacritty_terminal` VTE color into `(TerminalColor, is_dim)`.
pub fn map_vte_color(c: Color) -> (TerminalColor, bool) {
    match c {
        Color::Spec(rgb) => (TerminalColor::Rgb(rgb.r, rgb.g, rgb.b), false),
        Color::Indexed(idx) => (TerminalColor::Indexed(idx), false),
        Color::Named(named) => match named {
            NamedColor::Black => (TerminalColor::Indexed(0), false),
            NamedColor::Red => (TerminalColor::Indexed(1), false),
            NamedColor::Green => (TerminalColor::Indexed(2), false),
            NamedColor::Yellow => (TerminalColor::Indexed(3), false),
            NamedColor::Blue => (TerminalColor::Indexed(4), false),
            NamedColor::Magenta => (TerminalColor::Indexed(5), false),
            NamedColor::Cyan => (TerminalColor::Indexed(6), false),
            NamedColor::White => (TerminalColor::Indexed(7), false),
            NamedColor::BrightBlack => (TerminalColor::Indexed(8), false),
            NamedColor::BrightRed => (TerminalColor::Indexed(9), false),
            NamedColor::BrightGreen => (TerminalColor::Indexed(10), false),
            NamedColor::BrightYellow => (TerminalColor::Indexed(11), false),
            NamedColor::BrightBlue => (TerminalColor::Indexed(12), false),
            NamedColor::BrightMagenta => (TerminalColor::Indexed(13), false),
            NamedColor::BrightCyan => (TerminalColor::Indexed(14), false),
            NamedColor::BrightWhite => (TerminalColor::Indexed(15), false),
            NamedColor::DimBlack => (TerminalColor::Indexed(0), true),
            NamedColor::DimRed => (TerminalColor::Indexed(1), true),
            NamedColor::DimGreen => (TerminalColor::Indexed(2), true),
            NamedColor::DimYellow => (TerminalColor::Indexed(3), true),
            NamedColor::DimBlue => (TerminalColor::Indexed(4), true),
            NamedColor::DimMagenta => (TerminalColor::Indexed(5), true),
            NamedColor::DimCyan => (TerminalColor::Indexed(6), true),
            NamedColor::DimWhite => (TerminalColor::Indexed(7), true),
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Cursor => {
                (TerminalColor::DefaultFg, false)
            }
            NamedColor::DimForeground => (TerminalColor::DefaultFg, true),
            NamedColor::Background => (TerminalColor::DefaultBg, false),
        },
    }
}

/// Feeds raw VT100/ANSI bytes into an isolated in-memory `Term` and returns its [`TerminalSnapshot`].
/// Useful for deterministic unit tests of ANSI 16/256/RGB colors, `INVERSE`, `DECCKM`, and alt screen.
pub fn snapshot_from_vt_bytes(
    pane_id: &str,
    cols: u16,
    rows: u16,
    bytes: &[u8],
) -> TerminalSnapshot {
    let (tx, _rx) = std_mpsc::channel();
    let proxy = PtyEventProxy {
        title: Arc::new(Mutex::new(String::new())),
        latest_osc: Arc::new(Mutex::new(None)),
        input_tx: tx,
    };
    let dims = PtyDimensions {
        columns: usize::from(cols.max(20)),
        screen_lines: usize::from(rows.max(5)),
    };
    let mut term = Term::new(TermConfig::default(), &dims, proxy.clone());
    let mut processor: Processor = Processor::new();
    processor.advance(&mut term, bytes);
    build_snapshot(pane_id, &term, &proxy, 1)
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
    input_tx: Mutex<Option<std_mpsc::Sender<Vec<u8>>>>,
    child: Mutex<Box<dyn portable_pty::Child + Send + Sync>>,
    term: Arc<Mutex<Term<PtyEventProxy>>>,
    proxy: PtyEventProxy,
    tree_handle: ProcessTreeHandle,
    content_seq: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
    dirty: Arc<AtomicBool>,
    notify: Arc<Notify>,
    suppress_exit_event: Arc<AtomicBool>,
}

impl PtySession {
    /// Spawns a sandboxed interactive PTY process with `ARCCODE_ENV=1`, `ARCCODE_PANE_ID`,
    /// scrubbed host API keys, dedicated non-blocking writer with immediate `flush()`,
    /// and ~16 ms coalesced `UiEvent::TerminalSnapshotUpdated` streaming.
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
        // Mandatory anti-nesting guard (`ARCCODE_ENV=1`) + pane ID + truecolor TUI env + localhost proxy URL.
        cmd.env("ARCCODE_ENV", "1");
        cmd.env("ARCCODE_PANE_ID", &pane_id);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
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
        let mut raw_writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("pty take_writer failed: {e}"))?;

        let (input_tx, input_rx) = std_mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new()
            .name(format!("arccode-pty-writer-{pane_id}"))
            .spawn(move || {
                while let Ok(bytes) = input_rx.recv() {
                    if raw_writer.write_all(&bytes).is_err() || raw_writer.flush().is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| format!("spawn pty writer thread failed: {e}"))?;

        let proxy = PtyEventProxy {
            title: Arc::new(Mutex::new(String::new())),
            latest_osc: Arc::new(Mutex::new(None)),
            input_tx: input_tx.clone(),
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
        let dirty = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        let suppress_exit_event = Arc::new(AtomicBool::new(false));

        let tokio_handle = tokio::runtime::Handle::try_current().ok();
        let reader_direct_tx = if tokio_handle.is_none() {
            event_tx.clone()
        } else {
            None
        };

        if let (Some(handle), Some(tx)) = (tokio_handle, event_tx) {
            let term_for_task = Arc::clone(&term);
            let proxy_for_task = proxy.clone();
            let seq_for_task = Arc::clone(&content_seq);
            let alive_for_task = Arc::clone(&alive);
            let dirty_for_task = Arc::clone(&dirty);
            let notify_for_task = Arc::clone(&notify);
            let suppress_for_task = Arc::clone(&suppress_exit_event);
            let pane_for_task = pane_id.clone();

            handle.spawn(async move {
                loop {
                    if !dirty_for_task.swap(false, Ordering::AcqRel) {
                        if !alive_for_task.load(Ordering::Acquire) {
                            break;
                        }
                        notify_for_task.notified().await;
                        continue;
                    }
                    let snap_opt = term_for_task.lock().ok().map(|guard| {
                        let seq = seq_for_task.load(Ordering::SeqCst);
                        build_snapshot(&pane_for_task, &guard, &proxy_for_task, seq)
                    });
                    if let Some(snapshot) = snap_opt
                        && tx
                            .send(UiEvent::TerminalSnapshotUpdated { snapshot })
                            .await
                            .is_err()
                    {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(16)).await;
                }

                if !suppress_for_task.load(Ordering::Acquire) {
                    let _ = tx
                        .send(UiEvent::TerminalExited {
                            pane_id: pane_for_task,
                            exit_code: 0,
                        })
                        .await;
                }
            });
        }

        let term_ref = Arc::clone(&term);
        let proxy_ref = proxy.clone();
        let seq_ref = Arc::clone(&content_seq);
        let alive_ref = Arc::clone(&alive);
        let dirty_ref = Arc::clone(&dirty);
        let notify_ref = Arc::clone(&notify);
        let suppress_ref = Arc::clone(&suppress_exit_event);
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
                                if reader_direct_tx.is_some() {
                                    Some(build_snapshot(&pane_for_thread, &guard, &proxy_ref, seq))
                                } else {
                                    None
                                }
                            } else {
                                None
                            };
                            dirty_ref.store(true, Ordering::Release);
                            notify_ref.notify_one();
                            if let (Some(tx), Some(snapshot)) = (&reader_direct_tx, snap_opt) {
                                let _ =
                                    tx.blocking_send(UiEvent::TerminalSnapshotUpdated { snapshot });
                            }
                        }
                        Err(_) => break,
                    }
                }
                alive_ref.store(false, Ordering::Release);
                notify_ref.notify_one();
                if let Some(tx) = reader_direct_tx
                    && !suppress_ref.load(Ordering::Acquire)
                {
                    let _ = tx.blocking_send(UiEvent::TerminalExited {
                        pane_id: pane_for_thread,
                        exit_code: 0,
                    });
                }
            })
            .map_err(|e| format!("spawn pty reader thread failed: {e}"))?;

        Ok(Self {
            pane_id,
            master: Mutex::new(pair.master),
            input_tx: Mutex::new(Some(input_tx)),
            child: Mutex::new(child),
            term,
            proxy,
            tree_handle,
            content_seq,
            alive,
            dirty,
            notify,
            suppress_exit_event,
        })
    }

    /// Writes raw UTF-8/VT input bytes to the dedicated PTY writer channel (`flush()` per write).
    pub fn write_input(&self, bytes: &[u8]) -> Result<(), String> {
        let guard = self
            .input_tx
            .lock()
            .map_err(|_| String::from("writer lock"))?;
        let Some(tx) = guard.as_ref() else {
            return Err(String::from("pty writer closed"));
        };
        tx.send(bytes.to_vec())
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
        self.dirty.store(true, Ordering::Release);
        self.notify.notify_one();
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
                styled_rows: Vec::new(),
                cursor_col: 0,
                cursor_row: 0,
                app_cursor_mode: false,
                alt_screen: false,
                cursor_visible: true,
                title: String::new(),
                content_seq: seq,
                arccode_env_active: true,
            }
        }
    }

    /// Terminates the PTY child and its entire process tree immediately (Emergency Stop / Close).
    pub fn kill(&self) {
        self.suppress_exit_event.store(true, Ordering::Release);
        self.alive.store(false, Ordering::Release);
        self.notify.notify_one();
        if let Ok(mut tx_guard) = self.input_tx.lock() {
            tx_guard.take();
        }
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
    let mut styled_rows = Vec::with_capacity(rows);

    for row_idx in 0..rows {
        let line = Line(row_idx as i32);
        let mut row_str = String::with_capacity(cols);
        let mut spans: Vec<TerminalCellSpan> = Vec::new();
        let mut active_span: Option<TerminalCellSpan> = None;

        for col_idx in 0..cols {
            let cell = &grid[line][Column(col_idx)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            row_str.push(cell.c);

            let (fg, fg_dim) = map_vte_color(cell.fg);
            let (bg, _) = map_vte_color(cell.bg);
            let inverse = cell.flags.contains(Flags::INVERSE);
            let bold = cell.flags.contains(Flags::BOLD);
            let dim = fg_dim || cell.flags.contains(Flags::DIM);

            if let Some(ref mut cur) = active_span {
                if cur.fg == fg
                    && cur.bg == bg
                    && cur.inverse == inverse
                    && cur.bold == bold
                    && cur.dim == dim
                {
                    cur.text.push(cell.c);
                    continue;
                }
                let finished = active_span.take().expect("active span present");
                if !finished.text.trim_end().is_empty()
                    || finished.bg != TerminalColor::DefaultBg
                    || finished.inverse
                {
                    spans.push(finished);
                }
            }

            active_span = Some(TerminalCellSpan {
                start_col: u16::try_from(col_idx).unwrap_or(0),
                text: cell.c.to_string(),
                fg,
                bg,
                inverse,
                bold,
                dim,
            });
        }

        if let Some(mut finished) = active_span.take() {
            if finished.bg == TerminalColor::DefaultBg && !finished.inverse {
                let trimmed = finished.text.trim_end();
                if !trimmed.is_empty() {
                    finished.text = trimmed.to_string();
                    spans.push(finished);
                }
            } else {
                spans.push(finished);
            }
        }

        lines.push(row_str.trim_end().to_string());
        styled_rows.push(TerminalStyledRow { spans });
    }

    let cursor_pt = term.renderable_content().cursor.point;
    let cursor_row = u16::try_from(cursor_pt.line.0.max(0)).unwrap_or(0);
    let cursor_col = u16::try_from(cursor_pt.column.0).unwrap_or(0);
    let mode = *term.mode();
    let app_cursor_mode = mode.contains(TermMode::APP_CURSOR);
    let alt_screen = mode.contains(TermMode::ALT_SCREEN);
    let cursor_visible = mode.contains(TermMode::SHOW_CURSOR);
    let title = proxy.title.lock().map(|g| g.clone()).unwrap_or_default();

    TerminalSnapshot {
        pane_id: pane_id.to_string(),
        cols: u16::try_from(cols).unwrap_or(80),
        rows: u16::try_from(rows).unwrap_or(24),
        lines,
        styled_rows,
        cursor_col,
        cursor_row,
        app_cursor_mode,
        alt_screen,
        cursor_visible,
        title,
        content_seq,
        arccode_env_active: true,
    }
}
