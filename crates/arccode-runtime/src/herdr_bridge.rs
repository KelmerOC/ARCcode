//! Multi-agent orchestration bridge over `herdr-core` (`hc.exe`) (`ADR-007`, `ADR-011`).
//!
//! Preserves 100% of the user's real Windows environment (no `env_clear()`, no OAuth hijacking,
//! zero ARCcode keyring secret leakage), isolates file edits via `ResourceMediator` worktrees,
//! implements `#661`/`#8` verified prompt delivery, and cleans only session-labeled terminals (`#638`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arccode_core::agent_detect::{AgentState, OscSignal};
use arccode_core::agent_loop::{OrchestratedAgentKind, OrchestratedAgentRecord};
use serde::Deserialize;

use crate::cli_adapters::{CliSessionMonitor, find_binary_in_path, pilot_manifest_and_honesty};
use crate::mediator::ResourceMediator;
use crate::mediator::worktrees::AgentWorkspace;
use crate::platform;

/// Configuration for invoking `herdr-core` (`hc`).
#[derive(Debug, Clone)]
pub struct HerdrBridgeConfig {
    pub hc_binary: PathBuf,
    /// Optional `HC_SESSION` isolation name (useful for isolated automated tests).
    pub hc_session: Option<String>,
    /// ARCcode session label attached to every spawned terminal (`arccode_session=<id>`).
    pub arccode_session_id: String,
}

impl HerdrBridgeConfig {
    /// Resolves `hc.exe` from `.local-vendor/herdr/core` or `PATH`.
    pub fn discover(
        repo_or_exe_root: Option<&Path>,
        arccode_session_id: impl Into<String>,
    ) -> Option<Self> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(root) = repo_or_exe_root {
            #[cfg(windows)]
            {
                candidates.push(
                    root.join(".local-vendor")
                        .join("herdr")
                        .join("core")
                        .join("hc.exe"),
                );
                candidates.push(
                    root.join(".local-vendor")
                        .join("herdr")
                        .join("core")
                        .join("herdr-core.exe"),
                );
                candidates.push(root.join("herdr-core").join("hc.exe"));
            }
            #[cfg(not(windows))]
            {
                candidates.push(
                    root.join(".local-vendor")
                        .join("herdr")
                        .join("core")
                        .join("hc"),
                );
                candidates.push(
                    root.join(".local-vendor")
                        .join("herdr")
                        .join("core")
                        .join("herdr-core"),
                );
            }
        }
        let found = candidates
            .into_iter()
            .find(|p| p.is_file())
            .or_else(|| find_binary_in_path("hc"))
            .or_else(|| find_binary_in_path("herdr-core"))?;

        Some(Self {
            hc_binary: found,
            hc_session: std::env::var("HC_SESSION")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            arccode_session_id: arccode_session_id.into(),
        })
    }
}

/// Request to spawn an orchestrated agent terminal in `herdr-core`.
#[derive(Debug, Clone)]
pub struct SpawnAgentRequest {
    pub agent_id: String,
    pub kind: OrchestratedAgentKind,
    pub project_dir: PathBuf,
    pub initial_prompt: Option<String>,
    pub isolate_worktree: bool,
    pub use_arccode_proxy: bool,
    pub proxy_base_url: Option<String>,
    pub proxy_session_token: Option<String>,
}

/// Live runtime handle for a supervised terminal agent.
pub struct SupervisedAgentHandle {
    pub record: OrchestratedAgentRecord,
    pub workspace: Option<AgentWorkspace>,
    pub monitor: Option<CliSessionMonitor>,
}

#[derive(Debug, Deserialize)]
struct HcRunResponse {
    address: String,
}

#[derive(Debug, Deserialize)]
struct HcLsResponse {
    #[serde(default)]
    terminals: Vec<HcTerminalEntry>,
}

#[derive(Debug, Deserialize)]
struct HcTerminalEntry {
    address: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    status: Option<String>,
}

/// Bridge managing multi-agent terminals via `herdr-core` (`hc`).
#[derive(Debug, Clone)]
pub struct HerdrBridge {
    pub config: HerdrBridgeConfig,
}

impl HerdrBridge {
    pub fn new(config: HerdrBridgeConfig) -> Self {
        Self { config }
    }

    fn hc_command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(&self.config.hc_binary);
        cmd.args(args);
        if let Some(ref sess) = self.config.hc_session {
            cmd.env("HC_SESSION", sess);
        }
        platform::configure_background_command(&mut cmd);
        cmd
    }

    fn run_hc(&self, args: &[&str]) -> Result<String, String> {
        let out = self.hc_command(args).output().map_err(|e| {
            format!(
                "No se pudo ejecutar `{}`: {e}",
                self.config.hc_binary.display()
            )
        })?;
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(format!(
                "hc {:?} falló (exit {:?}): {} {}",
                args,
                out.status.code(),
                stdout.trim(),
                stderr.trim()
            ));
        }
        Ok(stdout)
    }

    /// Ensures the `herdr-core` server is running for the configured session.
    pub fn ensure_server_started(&self) -> Result<(), String> {
        if self.run_hc(&["server", "status", "--json"]).is_ok() {
            return Ok(());
        }
        self.run_hc(&["server", "start", "--json"]).map(|_| ())
    }

    /// Spawns a supervised terminal agent (`pwsh`/CLI) without wiping real user env or OAuth.
    pub async fn spawn_agent(
        &self,
        req: &SpawnAgentRequest,
        mediator: &ResourceMediator,
    ) -> Result<SupervisedAgentHandle, String> {
        self.ensure_server_started()?;

        let mut workspace = None;
        let mut working_dir = req.project_dir.clone();
        if req.isolate_worktree && req.project_dir.join(".git").exists() {
            let ws = mediator
                .worktrees
                .prepare_agent_workspace(&req.project_dir, &req.agent_id)
                .await
                .map_err(|e| e.to_string())?;
            working_dir = ws.work_dir.clone();
            workspace = Some(ws);
        }

        let (bin_prog, extra_args) = resolve_agent_launch_argv(req);
        let term_name = sanitize_hc_name(&req.agent_id);
        let lbl_session = format!("arccode_session={}", self.config.arccode_session_id);
        let lbl_agent = format!("arccode_agent={}", req.agent_id);
        let lbl_kind = format!("arccode_kind={}", req.kind.cli_id().unwrap_or("native"));
        let cwd_str = working_dir.to_string_lossy().to_string();

        let mut args_owned: Vec<String> = vec![
            String::from("run"),
            String::from("--bg"),
            String::from("--json"),
            String::from("--name"),
            term_name,
            String::from("--cwd"),
            cwd_str,
            String::from("--label"),
            lbl_session,
            String::from("--label"),
            lbl_agent,
            String::from("--label"),
            lbl_kind,
            bin_prog,
        ];
        args_owned.extend(extra_args);

        let mut cmd = Command::new(&self.config.hc_binary);
        cmd.args(&args_owned);
        if let Some(ref sess) = self.config.hc_session {
            cmd.env("HC_SESSION", sess);
        }
        // Strict ADR-007 security: never wipe user profile/OAuth env, never inject ARCcode keyring keys,
        // and only attach proxy variables when explicitly opted in with an ephemeral session token.
        if req.use_arccode_proxy
            && let (Some(base), Some(tok)) = (&req.proxy_base_url, &req.proxy_session_token)
        {
            cmd.env("OPENAI_BASE_URL", base);
            cmd.env("ANTHROPIC_BASE_URL", base);
            cmd.env("ARCCODE_PROXY_TOKEN", tok);
        }
        platform::configure_background_command(&mut cmd);

        let out = cmd
            .output()
            .map_err(|e| format!("Error iniciando agente vía herdr-core: {e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        if !out.status.success() {
            if let Some(ws) = workspace {
                let _ = mediator
                    .worktrees
                    .cleanup_worktree(&req.project_dir, &ws)
                    .await;
            }
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(format!("hc run falló: {} {}", stdout.trim(), stderr.trim()));
        }

        let parsed: HcRunResponse = serde_json::from_str(stdout.trim())
            .map_err(|e| format!("Respuesta inesperada de hc run: {e} ({stdout})"))?;
        let terminal_id = parsed.address;

        let monitor = req
            .kind
            .cli_id()
            .and_then(pilot_manifest_and_honesty)
            .map(|(manifest, _)| CliSessionMonitor::new(manifest, 0, 0));

        if let Some(ref prompt) = req.initial_prompt
            && !prompt.trim().is_empty()
        {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let _ = self.send_prompt_verified(&terminal_id, prompt);
        }

        let record = OrchestratedAgentRecord {
            agent_id: req.agent_id.clone(),
            kind: req.kind,
            display_name: req.kind.display_name().to_string(),
            terminal_id: Some(terminal_id),
            worktree_path: workspace
                .as_ref()
                .map(|w| w.work_dir.to_string_lossy().into_owned()),
            state: AgentState::Working,
            last_message: req
                .initial_prompt
                .clone()
                .unwrap_or_else(|| String::from("Sesión iniciada en terminal herdr-core")),
            created_at_ms: unix_now_ms(),
            uses_arccode_proxy: req.use_arccode_proxy,
        };

        Ok(SupervisedAgentHandle {
            record,
            workspace,
            monitor,
        })
    }

    /// Sends a prompt reliably (`#661`/`#8` mitigation: pre-submit pause + verification + retry Enter).
    pub fn send_prompt_verified(&self, terminal_id: &str, text: &str) -> Result<(), String> {
        let trimmed = text.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return Ok(());
        }
        let before = self.read_screen(terminal_id, 20).unwrap_or_default();
        std::thread::sleep(Duration::from_millis(100));
        self.run_hc(&["send", terminal_id, trimmed])?;
        std::thread::sleep(Duration::from_millis(150));

        let after = self.read_screen(terminal_id, 20).unwrap_or_default();
        let needle: String = trimmed
            .lines()
            .next()
            .unwrap_or(trimmed)
            .chars()
            .take(24)
            .collect();
        if after == before || (!needle.is_empty() && after.trim_end().ends_with(&needle)) {
            std::thread::sleep(Duration::from_millis(100));
            let _ = self.run_hc(&["keys", terminal_id, "enter"]);
        }
        Ok(())
    }

    /// Reads the current VT screen + scrollback tail from `herdr-core`.
    pub fn read_screen(&self, terminal_id: &str, lines: usize) -> Result<String, String> {
        let lines_str = lines.to_string();
        self.run_hc(&["read", terminal_id, "--lines", &lines_str])
    }

    /// Sends interrupt (`Ctrl+C`) to pause/stop the active turn in a terminal.
    pub fn pause_agent(&self, terminal_id: &str) -> Result<(), String> {
        self.run_hc(&["interrupt", terminal_id]).map(|_| ())
    }

    /// Kills a supervised terminal and releases its worktree if any.
    pub async fn cancel_agent(
        &self,
        terminal_id: &str,
        project_dir: &Path,
        workspace: Option<&AgentWorkspace>,
        mediator: &ResourceMediator,
    ) -> Result<(), String> {
        let res = self.run_hc(&["kill", terminal_id, "--json"]).map(|_| ());
        if let Some(ws) = workspace {
            let _ = mediator.worktrees.cleanup_worktree(project_dir, ws).await;
        }
        res
    }

    /// Polls agent status combining `hc ls --json` OSC 7501 status with ARCcode's hybrid DSL.
    pub fn poll_agent_state(
        &self,
        terminal_id: &str,
        monitor: Option<&mut CliSessionMonitor>,
    ) -> Result<AgentState, String> {
        let ls_json = self.run_hc(&["ls", "--all", "--json"])?;
        let parsed: HcLsResponse =
            serde_json::from_str(&ls_json).map_err(|e| format!("hc ls JSON inválido: {e}"))?;
        let Some(entry) = parsed
            .terminals
            .into_iter()
            .find(|t| t.address == terminal_id)
        else {
            return Ok(AgentState::Done);
        };
        if entry.state != "live" {
            return Ok(AgentState::Done);
        }

        let osc = entry.status.as_deref().map(|st| OscSignal::Title {
            title: st.to_string(),
        });

        if let Some(mon) = monitor {
            let scr = self.read_screen(terminal_id, 24).unwrap_or_default();
            let lines: Vec<String> = scr.lines().map(str::to_string).collect();
            let seq = scr.len() as u64;
            let (state, _, _) =
                mon.poll(&lines, osc.as_ref(), seq, 0, 0, false, true, unix_now_ms());
            return Ok(state);
        }

        Ok(match entry.status.as_deref() {
            Some("working") => AgentState::Working,
            Some("blocked") => AgentState::Blocked,
            Some("done") => AgentState::Done,
            Some("error") => AgentState::Error,
            _ => AgentState::Idle,
        })
    }

    /// Kills ONLY terminals labeled with `arccode_session == self.config.arccode_session_id` (`#638` safe cleanup).
    pub fn cleanup_session_agents(&self) -> Result<usize, String> {
        let label_filter = format!("arccode_session={}", self.config.arccode_session_id);
        let Ok(ls_json) = self.run_hc(&["ls", "--all", "--label", &label_filter, "--json"]) else {
            return Ok(0);
        };
        let Ok(parsed) = serde_json::from_str::<HcLsResponse>(&ls_json) else {
            return Ok(0);
        };
        let mut killed = 0usize;
        for term in parsed.terminals {
            if term.state == "live" {
                let _ = self.run_hc(&["kill", &term.address, "--json"]);
                killed += 1;
            }
            let _ = self.run_hc(&["rm", &term.address]);
        }
        Ok(killed)
    }
}

fn resolve_agent_launch_argv(req: &SpawnAgentRequest) -> (String, Vec<String>) {
    if let Some(cli) = req.kind.cli_id() {
        if let Some(path) = find_binary_in_path(cli) {
            return (path.to_string_lossy().to_string(), Vec::new());
        }
        return (cli.to_string(), Vec::new());
    }
    // Parallel Native agent slot starts a real user PowerShell session if launched inside Herdr terminal.
    #[cfg(windows)]
    {
        if let Some(pwsh) = find_binary_in_path("pwsh") {
            return (pwsh.to_string_lossy().to_string(), Vec::new());
        }
        (String::from("powershell.exe"), Vec::new())
    }
    #[cfg(not(windows))]
    {
        (String::from("sh"), Vec::new())
    }
}

fn sanitize_hc_name(raw: &str) -> String {
    let mut out = String::with_capacity(32);
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('-');
        }
        if out.len() >= 32 {
            break;
        }
    }
    if out.is_empty() {
        String::from("arccode-agent")
    } else {
        out
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
