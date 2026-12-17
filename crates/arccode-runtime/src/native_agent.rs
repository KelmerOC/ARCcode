//! Native coding agent loop (`Build`/`Plan`, `Safe`/`Turbo`, 6 project-scoped tools,
//! progressive edits, real `pwsh` execution preserving user env, and atomic `/undo` checkpoints).

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arccode_core::UiEvent;
use arccode_core::agent_loop::{
    AgentStepEvent, AgentStepKind, NativeTurnSummary, ToolCallRecord, apply_progressive_edit,
};
use arccode_core::cir::{CirSession, ContentBlock, Role};
use arccode_core::commands::{ExecutionMode, WorkMode};
use arccode_core::context_trim::{HeadTailPolicy, trim_head_tail};
use arccode_core::guard::TurnRequirements;
use arccode_core::router::{ComboConfig, ComboRouter};
use arccode_core::sandbox::{SandboxPolicy, TurboGuardrails, UndoRedoEntry, UndoRedoStack};
use arccode_storage::checkpoints::{CheckpointRecord, save_checkpoint};
use arccode_storage::db::StorageDb;
use arccode_storage::secrets::SecretStore;
use arccode_storage::shadow_git::ShadowGitRepo;
use arccode_storage::{AppPaths, write_truncated_output};
use tokio::sync::{mpsc, watch};

use crate::approval::ApprovalCoordinator;
use crate::executor::{
    DegradedModelRecord, ExecutionContext, ExecutorError, PaidModelRecord, execute_combo_turn,
};
use crate::platform::{self, ProcessTreeHandle};
use crate::providers::LlmTransport;
use crate::secret_redactor::SecretRedactor;
use crate::tokens::TokenEstimator;

const DEFAULT_MAX_STEPS: usize = 12;
const DEFAULT_CMD_TIMEOUT_SECS: u64 = 30;
const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", ".local-vendor"];

/// Builds the JSON tool schemas passed to LLM providers (`OpenAI` / `AI Studio`).
pub fn native_tool_schemas(work_mode: WorkMode) -> Vec<serde_json::Value> {
    let mut schemas = vec![
        serde_json::json!({
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Lee un archivo dentro del proyecto activo con números de línea opcionales.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Ruta relativa al proyecto" },
                        "start_line": { "type": "integer", "description": "Línea inicial (1-based)" },
                        "end_line": { "type": "integer", "description": "Línea final inclusive (1-based)" }
                    },
                    "required": ["path"]
                }
            }
        }),
        serde_json::json!({
            "type": "function",
            "function": {
                "name": "list_dir",
                "description": "Lista archivos y subcarpetas dentro del proyecto (omitiendo .git y target).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Subcarpeta opcional relativa al proyecto" },
                        "pattern": { "type": "string", "description": "Filtro opcional de subcadena o extensión (ej. .rs)" }
                    }
                }
            }
        }),
        serde_json::json!({
            "type": "function",
            "function": {
                "name": "grep",
                "description": "Busca texto literal en archivos del proyecto.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string", "description": "Texto literal a buscar" },
                        "path": { "type": "string", "description": "Subcarpeta o archivo opcional" },
                        "max_results": { "type": "integer", "description": "Máximo de coincidencias (default 50)" }
                    },
                    "required": ["pattern"]
                }
            }
        }),
    ];

    if work_mode.allows_write_tools() {
        schemas.push(serde_json::json!({
            "type": "function",
            "function": {
                "name": "write_file",
                "description": "Crea o sobrescribe un archivo dentro del proyecto activo.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Ruta relativa al proyecto" },
                        "content": { "type": "string", "description": "Contenido completo del archivo" }
                    },
                    "required": ["path", "content"]
                }
            }
        }));
        schemas.push(serde_json::json!({
            "type": "function",
            "function": {
                "name": "edit_file",
                "description": "Reemplaza un bloque específico de código/texto dentro de un archivo existente.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Ruta relativa al proyecto" },
                        "old_text": { "type": "string", "description": "Texto actual a reemplazar" },
                        "new_text": { "type": "string", "description": "Nuevo texto de reemplazo" }
                    },
                    "required": ["path", "old_text", "new_text"]
                }
            }
        }));
        schemas.push(serde_json::json!({
            "type": "function",
            "function": {
                "name": "run_command",
                "description": "Ejecuta un comando en PowerShell/terminal heredando el entorno real del usuario.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "command": { "type": "string", "description": "Comando a ejecutar" },
                        "cwd": { "type": "string", "description": "Subcarpeta opcional relativa al proyecto" },
                        "timeout_secs": { "type": "integer", "description": "Timeout en segundos (máx 120)" }
                    },
                    "required": ["command"]
                }
            }
        }));
    }

    schemas
}

/// Returns `true` when `tool_name` mutates files or runs shell commands.
pub fn is_mutating_tool(tool_name: &str) -> bool {
    matches!(tool_name, "write_file" | "edit_file" | "run_command")
}

/// Mutable dependencies required to execute a multi-step native agent turn.
pub struct NativeAgentContext<'a> {
    pub paths: &'a AppPaths,
    pub db: &'a Arc<StdMutex<StorageDb>>,
    pub project_dir: &'a Path,
    pub thread_id: &'a str,
    pub work_mode: WorkMode,
    pub execution_mode: ExecutionMode,
    pub max_steps: Option<usize>,
    pub transport: &'a Arc<dyn LlmTransport>,
    pub router: &'a mut ComboRouter,
    pub combo: &'a ComboConfig,
    pub session: &'a mut CirSession,
    pub estimator: &'a mut TokenEstimator,
    pub secrets: &'a dyn SecretStore,
    pub ollama_base_url: Option<&'a str>,
    pub redactor: &'a SecretRedactor,
    pub approvals: &'a Arc<StdMutex<ApprovalCoordinator>>,
    pub undo_stack: &'a mut UndoRedoStack,
    pub paid_records: &'a mut Vec<PaidModelRecord>,
    pub degraded_records: &'a mut Vec<DegradedModelRecord>,
    pub event_tx: Option<&'a mpsc::Sender<UiEvent>>,
    pub step_tx: Option<&'a mpsc::UnboundedSender<AgentStepEvent>>,
    pub cancel_rx: &'a mut watch::Receiver<bool>,
}

/// Runs the native coding agent loop until completion, cancellation, or `max_steps`.
pub async fn run_native_agent_turn(
    ctx: NativeAgentContext<'_>,
) -> Result<NativeTurnSummary, ExecutorError> {
    let max_steps = ctx.max_steps.unwrap_or(DEFAULT_MAX_STEPS).max(1);
    let mut seq = 1u64;
    let mut total_failovers = 0usize;
    let mut tool_calls_executed = 0usize;
    let mut checkpoint_taken_for_turn = false;
    let tool_schemas = native_tool_schemas(ctx.work_mode);

    ensure_system_instruction(ctx.session, ctx.project_dir, ctx.work_mode);
    emit_step(
        ctx.step_tx,
        &mut seq,
        ctx.thread_id,
        0,
        AgentStepKind::TurnStarted,
        if ctx.work_mode == WorkMode::Plan {
            "Iniciando análisis en modo Plan (solo lectura)"
        } else {
            "Iniciando turno de agente nativo"
        },
        None,
    );

    let mut last_provider = ctx.session.frozen_profile.provider_id.clone();
    let mut last_model = ctx.session.frozen_profile.model_id.clone();
    let mut final_text = String::new();

    for step in 1..=max_steps {
        if *ctx.cancel_rx.borrow() {
            return Err(ExecutorError::Cancelled499);
        }

        emit_step(
            ctx.step_tx,
            &mut seq,
            ctx.thread_id,
            step,
            AgentStepKind::Thinking,
            format!("Paso {step}: consultando modelo"),
            None,
        );

        let est_tokens = ctx.estimator.estimate_cir_messages(&ctx.session.messages);
        let req = TurnRequirements {
            estimated_prompt_tokens: est_tokens,
            needs_tools: true,
            needs_json_schema: false,
            needs_vision: false,
        };

        let outcome = execute_combo_turn(ExecutionContext {
            transport: ctx.transport,
            router: ctx.router,
            combo: ctx.combo,
            session: ctx.session,
            estimator: ctx.estimator,
            secrets: ctx.secrets,
            paid_records: Some(ctx.paid_records),
            degraded_records: Some(ctx.degraded_records),
            ollama_base_url: ctx.ollama_base_url,
            redactor: ctx.redactor,
            thread_id: ctx.thread_id,
            requirements: &req,
            tools: &tool_schemas,
            event_tx: ctx.event_tx,
            cancel_rx: ctx.cancel_rx,
        })
        .await?;

        total_failovers += outcome.failovers_used;
        last_provider = outcome.provider_id.clone();
        last_model = outcome.model_id.clone();

        if outcome.tool_calls.is_empty() {
            final_text = outcome.final_text;
            emit_step(
                ctx.step_tx,
                &mut seq,
                ctx.thread_id,
                step,
                AgentStepKind::TurnFinished,
                format!("Completado con {last_provider}/{last_model}"),
                None,
            );
            return Ok(NativeTurnSummary {
                thread_id: ctx.thread_id.to_string(),
                provider_id: last_provider,
                model_id: last_model,
                final_text,
                steps_taken: step,
                tool_calls_executed,
                failovers_used: total_failovers,
            });
        }

        for tc in &outcome.tool_calls {
            if *ctx.cancel_rx.borrow() {
                return Err(ExecutorError::Cancelled499);
            }

            let mutating = is_mutating_tool(&tc.name);
            let preview = format_tool_preview(tc);
            emit_step(
                ctx.step_tx,
                &mut seq,
                ctx.thread_id,
                step,
                AgentStepKind::ToolRequested,
                format!("Herramienta: {}", tc.name),
                Some(preview.clone()),
            );

            if mutating && !ctx.work_mode.allows_write_tools() {
                let err_msg = format!(
                    "Modo Plan (solo lectura) bloqueó `{}`: cambia a modo Construir (Build) para modificar archivos o ejecutar comandos.",
                    tc.name
                );
                push_tool_result(ctx.session, ctx.estimator, &tc.id, &err_msg, true);
                emit_step(
                    ctx.step_tx,
                    &mut seq,
                    ctx.thread_id,
                    step,
                    AgentStepKind::ToolCompleted,
                    format!("Bloqueado en modo Plan: {}", tc.name),
                    Some(err_msg),
                );
                continue;
            }

            if mutating {
                if let Err(denied_msg) =
                    gate_mutating_tool(&ctx, tc, &preview, step, &mut seq).await
                {
                    push_tool_result(ctx.session, ctx.estimator, &tc.id, &denied_msg, true);
                    emit_step(
                        ctx.step_tx,
                        &mut seq,
                        ctx.thread_id,
                        step,
                        AgentStepKind::ToolCompleted,
                        format!("Acción cancelada/denegada: {}", tc.name),
                        Some(denied_msg),
                    );
                    continue;
                }

                if !checkpoint_taken_for_turn {
                    checkpoint_taken_for_turn = true;
                    let _ = create_turn_checkpoint(
                        ctx.paths,
                        ctx.db,
                        ctx.project_dir,
                        ctx.thread_id,
                        ctx.session,
                        ctx.undo_stack,
                        ctx.event_tx,
                    )
                    .await;
                }
            }

            let run_id = format!("{}-s{step}-{}", ctx.thread_id, tc.name);
            let (output, is_err) =
                execute_single_tool(ctx.paths, ctx.project_dir, ctx.redactor, &run_id, tc).await;
            let redacted = ctx.redactor.redact(&output);
            tool_calls_executed += 1;
            ctx.session.record_tool_completion(&tc.id);
            push_tool_result(ctx.session, ctx.estimator, &tc.id, &redacted, is_err);

            emit_step(
                ctx.step_tx,
                &mut seq,
                ctx.thread_id,
                step,
                AgentStepKind::ToolCompleted,
                if is_err {
                    format!("{} terminó con aviso/error", tc.name)
                } else {
                    format!("{} completado", tc.name)
                },
                Some(truncate_preview(&redacted, 240)),
            );
        }

        final_text = outcome.final_text;
    }

    let summary_text = if final_text.trim().is_empty() {
        format!(
            "Se alcanzó el límite de {max_steps} pasos de herramientas ({tool_calls_executed} ejecuciones)."
        )
    } else {
        final_text
    };
    emit_step(
        ctx.step_tx,
        &mut seq,
        ctx.thread_id,
        max_steps,
        AgentStepKind::TurnFinished,
        "Límite de pasos alcanzado (resumen generado)",
        None,
    );

    Ok(NativeTurnSummary {
        thread_id: ctx.thread_id.to_string(),
        provider_id: last_provider,
        model_id: last_model,
        final_text: summary_text,
        steps_taken: max_steps,
        tool_calls_executed,
        failovers_used: total_failovers,
    })
}

async fn gate_mutating_tool(
    ctx: &NativeAgentContext<'_>,
    tc: &ToolCallRecord,
    preview: &str,
    step: usize,
    seq: &mut u64,
) -> Result<(), String> {
    let args: serde_json::Value =
        serde_json::from_str(&tc.args_json).unwrap_or_else(|_| serde_json::json!({}));
    let target_path = args.get("path").and_then(|v| v.as_str());
    let policy = SandboxPolicy::for_worktree(ctx.project_dir.to_string_lossy(), ctx.thread_id);

    if ctx.execution_mode == ExecutionMode::Turbo {
        return (TurboGuardrails).validate_action(preview, target_path, &policy);
    }

    // Safe Mode: request explicit approval through ApprovalCoordinator + UI event.
    let req_id = format!("apr-{}-{}-{}", ctx.thread_id, step, tc.id);
    let now_ms = unix_now_ms_u64();
    let rx = {
        let mut guard = ctx.approvals.lock().expect("approval lock poisoned");
        guard
            .request_approval(&req_id, true, ctx.work_mode, now_ms)
            .map_err(|e| format!("Aprobación rechazada: {e:?}"))?
    };

    emit_step(
        ctx.step_tx,
        seq,
        ctx.thread_id,
        step,
        AgentStepKind::ApprovalPending,
        format!("Esperando aprobación para {}", tc.name),
        Some(preview.to_string()),
    );
    if let Some(tx) = ctx.event_tx {
        let _ = tx
            .send(UiEvent::ApprovalRequested {
                request_id: req_id.clone(),
                thread_id: ctx.thread_id.to_string(),
                command_preview: preview.to_string(),
                is_write_action: true,
            })
            .await;
    }

    let mut cancel_rx = ctx.cancel_rx.clone();
    tokio::select! {
        _ = cancel_rx.changed() => {
            Err(String::from("Operación cancelada por el usuario."))
        }
        res = rx => {
            match res {
                Ok(decision) if decision.approved => Ok(()),
                Ok(decision) => Err(decision.reason.unwrap_or_else(|| String::from("El usuario rechazó la acción."))),
                Err(_) => Err(String::from("La solicitud de aprobación fue cancelada.")),
            }
        }
    }
}

async fn create_turn_checkpoint(
    paths: &AppPaths,
    db: &Arc<StdMutex<StorageDb>>,
    project_dir: &Path,
    thread_id: &str,
    session: &CirSession,
    undo_stack: &mut UndoRedoStack,
    event_tx: Option<&mpsc::Sender<UiEvent>>,
) -> Result<String, String> {
    let shadow = ShadowGitRepo::init_external(project_dir, paths).map_err(|e| e.to_string())?;
    let label = format!("native-turn-{thread_id}");
    let oid = shadow
        .create_checkpoint(&label)
        .map_err(|e| e.to_string())?;
    let cir_json = serde_json::to_string(session).map_err(|e| e.to_string())?;
    let now_ms = unix_now_ms_u64() as i64;
    let cp_id = format!("cp-{thread_id}-{now_ms}");
    {
        let guard = db.lock().expect("db lock poisoned");
        let _ = save_checkpoint(
            &guard,
            &CheckpointRecord {
                id: cp_id.clone(),
                project_hash: shadow.project_hash.clone(),
                agent_id: String::from("native"),
                thread_id: thread_id.to_string(),
                commit_oid: oid.clone(),
                cir_json: cir_json.clone(),
                label: label.clone(),
                created_at_ms: now_ms,
            },
        );
    }
    undo_stack.push(UndoRedoEntry {
        checkpoint_id: cp_id.clone(),
        commit_oid: oid,
        cir_snapshot_json: cir_json,
        label: label.clone(),
    });
    if let Some(tx) = event_tx {
        let _ = tx
            .send(UiEvent::CheckpointCreated {
                checkpoint_id: cp_id.clone(),
                agent_id: String::from("native"),
                label,
            })
            .await;
        let _ = tx
            .send(UiEvent::UndoRedoStatus {
                can_undo: undo_stack.can_undo(),
                can_redo: undo_stack.can_redo(),
                last_checkpoint_id: undo_stack.latest_checkpoint_id().map(str::to_string),
            })
            .await;
    }
    Ok(cp_id)
}

/// Executes one validated tool inside `project_dir` (exposed for direct unit testing too).
pub async fn execute_single_tool(
    paths: &AppPaths,
    project_dir: &Path,
    redactor: &SecretRedactor,
    run_id: &str,
    tc: &ToolCallRecord,
) -> (String, bool) {
    let args: serde_json::Value = match serde_json::from_str(&tc.args_json) {
        Ok(v) => v,
        Err(e) => return (format!("JSON de argumentos inválido: {e}"), true),
    };

    match tc.name.as_str() {
        "read_file" => {
            let Some(raw_path) = args.get("path").and_then(|v| v.as_str()) else {
                return (String::from("Falta el parámetro obligatorio `path`."), true);
            };
            let start = args.get("start_line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let end = args
                .get("end_line")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            match tool_read_file(project_dir, raw_path, start, end) {
                Ok(out) => (out, false),
                Err(e) => (e, true),
            }
        }
        "list_dir" => {
            let sub = args.get("path").and_then(|v| v.as_str());
            let pat = args.get("pattern").and_then(|v| v.as_str());
            match tool_list_dir(project_dir, sub, pat) {
                Ok(out) => (out, false),
                Err(e) => (e, true),
            }
        }
        "grep" => {
            let Some(pattern) = args.get("pattern").and_then(|v| v.as_str()) else {
                return (
                    String::from("Falta el parámetro obligatorio `pattern`."),
                    true,
                );
            };
            let sub = args.get("path").and_then(|v| v.as_str());
            let max_results = args
                .get("max_results")
                .and_then(|v| v.as_u64())
                .unwrap_or(50) as usize;
            match tool_grep(project_dir, pattern, sub, max_results) {
                Ok(out) => (out, false),
                Err(e) => (e, true),
            }
        }
        "write_file" => {
            let Some(raw_path) = args.get("path").and_then(|v| v.as_str()) else {
                return (String::from("Falta el parámetro obligatorio `path`."), true);
            };
            let Some(content) = args.get("content").and_then(|v| v.as_str()) else {
                return (
                    String::from("Falta el parámetro obligatorio `content`."),
                    true,
                );
            };
            match tool_write_file(project_dir, raw_path, content) {
                Ok(out) => (out, false),
                Err(e) => (e, true),
            }
        }
        "edit_file" => {
            let Some(raw_path) = args.get("path").and_then(|v| v.as_str()) else {
                return (String::from("Falta el parámetro obligatorio `path`."), true);
            };
            let Some(old_text) = args.get("old_text").and_then(|v| v.as_str()) else {
                return (
                    String::from("Falta el parámetro obligatorio `old_text`."),
                    true,
                );
            };
            let Some(new_text) = args.get("new_text").and_then(|v| v.as_str()) else {
                return (
                    String::from("Falta el parámetro obligatorio `new_text`."),
                    true,
                );
            };
            match tool_edit_file(project_dir, raw_path, old_text, new_text) {
                Ok(out) => (out, false),
                Err(e) => (e, true),
            }
        }
        "run_command" => {
            let Some(command) = args.get("command").and_then(|v| v.as_str()) else {
                return (
                    String::from("Falta el parámetro obligatorio `command`."),
                    true,
                );
            };
            let sub = args.get("cwd").and_then(|v| v.as_str());
            let timeout_secs = args
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(DEFAULT_CMD_TIMEOUT_SECS)
                .clamp(1, 120);
            tool_run_command(
                paths,
                project_dir,
                redactor,
                run_id,
                command,
                sub,
                timeout_secs,
            )
            .await
        }
        other => (format!("Herramienta desconocida: `{other}`"), true),
    }
}

fn resolve_project_path(project_dir: &Path, raw_path: &str) -> Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(String::from("La ruta no puede estar vacía."));
    }
    let root = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    let candidate = Path::new(trimmed);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        root.join(candidate)
    };

    // Normalize lexical `.` / `..` before checking containment.
    let mut normalized = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err(format!("Ruta fuera del proyecto: `{trimmed}`"));
                }
            }
            other => normalized.push(other),
        }
    }

    let lower = normalized
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    if lower.contains("/.ssh") || lower.contains("/.aws") {
        return Err(format!("Acceso bloqueado a ruta sensible: `{trimmed}`"));
    }

    if let Ok(canon) = fs::canonicalize(&normalized) {
        if !canon.starts_with(&root) {
            return Err(format!("Ruta fuera del proyecto activo: `{trimmed}`"));
        }
        return Ok(canon);
    }

    if !normalized.starts_with(&root) {
        return Err(format!("Ruta fuera del proyecto activo: `{trimmed}`"));
    }
    Ok(normalized)
}

fn tool_read_file(
    project_dir: &Path,
    raw_path: &str,
    start_line: usize,
    end_line: Option<usize>,
) -> Result<String, String> {
    let path = resolve_project_path(project_dir, raw_path)?;
    let raw =
        fs::read_to_string(&path).map_err(|e| format!("No se pudo leer `{raw_path}`: {e}"))?;
    let lines: Vec<&str> = raw.lines().collect();
    let total = lines.len();
    let start = start_line.max(1);
    if total == 0 {
        return Ok(format!("{raw_path}: (archivo vacío)"));
    }
    if start > total {
        return Err(format!(
            "`start_line` ({start}) excede el total de líneas ({total}) en `{raw_path}`."
        ));
    }
    let end = end_line
        .unwrap_or((start + 249).min(total))
        .min(total)
        .max(start);
    let numbered: String = lines[start - 1..end]
        .iter()
        .enumerate()
        .map(|(i, l)| format!("{}: {l}", start + i))
        .collect::<Vec<_>>()
        .join("\n");
    let trim = trim_head_tail(&numbered, &HeadTailPolicy::default(), None);
    Ok(format!(
        "{raw_path} (líneas {start}-{end} de {total}):\n{}",
        trim.text
    ))
}

fn tool_list_dir(
    project_dir: &Path,
    sub: Option<&str>,
    pattern: Option<&str>,
) -> Result<String, String> {
    let base = match sub.map(str::trim).filter(|s| !s.is_empty() && *s != ".") {
        Some(s) => resolve_project_path(project_dir, s)?,
        None => fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf()),
    };
    let root = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    let mut entries = Vec::new();
    collect_files_recursive(&root, &base, pattern, 200, &mut entries);
    if entries.is_empty() {
        Ok(String::from("(sin coincidencias)"))
    } else {
        Ok(entries.join("\n"))
    }
}

fn collect_files_recursive(
    root: &Path,
    dir: &Path,
    pattern: Option<&str>,
    limit: usize,
    out: &mut Vec<String>,
) {
    if out.len() >= limit {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<PathBuf> = read_dir.flatten().map(|e| e.path()).collect();
    items.sort();
    for path in items {
        if out.len() >= limit {
            break;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if SKIP_DIRS.contains(&name) {
            continue;
        }
        if path.is_dir() {
            collect_files_recursive(root, &path, pattern, limit, out);
        } else {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if pattern.is_none_or(|p| rel.contains(p)) {
                out.push(rel);
            }
        }
    }
}

fn tool_grep(
    project_dir: &Path,
    pattern: &str,
    sub: Option<&str>,
    max_results: usize,
) -> Result<String, String> {
    if pattern.is_empty() {
        return Err(String::from("El patrón de búsqueda no puede estar vacío."));
    }
    let root = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    let target = match sub.map(str::trim).filter(|s| !s.is_empty() && *s != ".") {
        Some(s) => resolve_project_path(project_dir, s)?,
        None => root.clone(),
    };
    let mut files = Vec::new();
    if target.is_file() {
        if let Ok(rel) = target.strip_prefix(&root) {
            files.push(rel.to_string_lossy().replace('\\', "/"));
        }
    } else {
        collect_files_recursive(&root, &target, None, 500, &mut files);
    }

    let cap = max_results.clamp(1, 200);
    let mut matches = Vec::new();
    for rel in files {
        if matches.len() >= cap {
            break;
        }
        let full = root.join(&rel);
        let Ok(content) = fs::read_to_string(&full) else {
            continue;
        };
        for (idx, line) in content.lines().enumerate() {
            if line.contains(pattern) {
                matches.push(format!(
                    "{rel}:{}: {}",
                    idx + 1,
                    truncate_preview(line.trim(), 160)
                ));
                if matches.len() >= cap {
                    break;
                }
            }
        }
    }
    if matches.is_empty() {
        Ok(format!("Sin coincidencias para `{pattern}`."))
    } else {
        Ok(matches.join("\n"))
    }
}

fn tool_write_file(project_dir: &Path, raw_path: &str, content: &str) -> Result<String, String> {
    let path = resolve_project_path(project_dir, raw_path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Error creando carpetas: {e}"))?;
    }
    fs::write(&path, content).map_err(|e| format!("Error escribiendo `{raw_path}`: {e}"))?;
    Ok(format!(
        "Archivo escrito: `{raw_path}` ({} bytes, {} líneas).",
        content.len(),
        content.lines().count()
    ))
}

fn tool_edit_file(
    project_dir: &Path,
    raw_path: &str,
    old_text: &str,
    new_text: &str,
) -> Result<String, String> {
    let path = resolve_project_path(project_dir, raw_path)?;
    let orig =
        fs::read_to_string(&path).map_err(|e| format!("No se pudo leer `{raw_path}`: {e}"))?;
    let outcome = apply_progressive_edit(&orig, old_text, new_text)?;
    fs::write(&path, &outcome.updated_text)
        .map_err(|e| format!("Error guardando `{raw_path}`: {e}"))?;
    Ok(format!(
        "Editado `{raw_path}` (estrategia {:?}):\n{}",
        outcome.strategy, outcome.diff_preview
    ))
}

async fn tool_run_command(
    paths: &AppPaths,
    project_dir: &Path,
    redactor: &SecretRedactor,
    run_id: &str,
    command: &str,
    sub_cwd: Option<&str>,
    timeout_secs: u64,
) -> (String, bool) {
    let cwd = match sub_cwd
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != ".")
    {
        Some(s) => match resolve_project_path(project_dir, s) {
            Ok(p) => p,
            Err(e) => return (e, true),
        },
        None => project_dir.to_path_buf(),
    };

    let command_owned = command.to_string();
    let paths_clone = paths.clone();
    let redactor_clone = redactor.clone();
    let run_id_owned = run_id.to_string();

    let join = tokio::task::spawn_blocking(move || {
        execute_shell_inherited_env(
            &paths_clone,
            &redactor_clone,
            &run_id_owned,
            &command_owned,
            &cwd,
            timeout_secs,
        )
    })
    .await;

    match join {
        Ok(res) => res,
        Err(e) => (format!("Error interno ejecutando comando: {e}"), true),
    }
}

fn execute_shell_inherited_env(
    paths: &AppPaths,
    redactor: &SecretRedactor,
    run_id: &str,
    command: &str,
    cwd: &Path,
    timeout_secs: u64,
) -> (String, bool) {
    let (prog, args) = resolve_user_shell_command(command);
    let mut cmd = Command::new(&prog);
    cmd.args(&args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // Inherit user's real environment (NEVER env_clear()); only strip ARCcode internal env vars if any.
    for (k, _) in std::env::vars_os() {
        let key = k.to_string_lossy();
        if key.starts_with("ARCCODE_INTERNAL_") {
            cmd.env_remove(&*key);
        }
    }
    cmd.env("ARCCODE_ENV", "1");
    platform::configure_background_command(&mut cmd);

    let tree = ProcessTreeHandle::new().ok();
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (format!("No se pudo iniciar `{prog}`: {e}"), true),
    };
    if let Some(ref handle) = tree {
        let _ = handle.attach_pid(child.id());
    }

    let stdout_handle = child.stdout.take();
    let stderr_handle = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(mut s) = stdout_handle {
            let _ = s.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let err_thread = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(mut s) = stderr_handle {
            let _ = s.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    timed_out = true;
                    if let Some(ref handle) = tree {
                        handle.kill_tree();
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break None,
        }
    };

    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    let exit_code = status.and_then(|s| s.code()).unwrap_or(-1);

    let mut combined = String::new();
    if !stdout.is_empty() {
        combined.push_str(&stdout);
    }
    if !stderr.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }
    if timed_out {
        combined.push_str(&format!("\n[Timeout tras {timeout_secs} s]"));
    }

    let redacted = redactor.redact(&combined);
    let policy = HeadTailPolicy::default();
    let pointer = if redacted.lines().count() > policy.max_lines {
        write_truncated_output(paths, run_id, &redacted)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    } else {
        None
    };
    let trimmed = trim_head_tail(&redacted, &policy, pointer.as_deref());
    let summary = format!(
        "exit_code={exit_code}\n{}",
        if trimmed.text.trim().is_empty() {
            "(sin salida)"
        } else {
            trimmed.text.trim()
        }
    );
    (summary, timed_out || exit_code != 0)
}

fn resolve_user_shell_command(command: &str) -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        if let Some(pwsh) = crate::cli_adapters::find_binary_in_path("pwsh") {
            return (
                pwsh.to_string_lossy().to_string(),
                vec![
                    String::from("-NoLogo"),
                    String::from("-NoProfile"),
                    String::from("-NonInteractive"),
                    String::from("-Command"),
                    command.to_string(),
                ],
            );
        }
        (
            String::from("powershell.exe"),
            vec![
                String::from("-NoLogo"),
                String::from("-NoProfile"),
                String::from("-NonInteractive"),
                String::from("-Command"),
                command.to_string(),
            ],
        )
    }
    #[cfg(not(windows))]
    {
        (
            String::from("sh"),
            vec![String::from("-c"), command.to_string()],
        )
    }
}

fn ensure_system_instruction(session: &mut CirSession, project_dir: &Path, work_mode: WorkMode) {
    let has_system = session.messages.iter().any(|m| m.role == Role::System);
    if has_system {
        return;
    }
    let mode_desc = if work_mode == WorkMode::Plan {
        "Estás en modo Plan (solo lectura: analiza y propone sin modificar archivos)."
    } else {
        "Estás en modo Construir (puedes usar herramientas de lectura, edición y terminal dentro del proyecto)."
    };
    let text = format!(
        "Eres el agente nativo de ARCcode trabajando en `{}`. {mode_desc} Responde de forma clara y en el idioma del usuario. Cita solo archivos y salidas realmente observadas.",
        project_dir.display()
    );
    // Insert pinned system instruction at index 0.
    let mut existing = std::mem::take(&mut session.messages);
    session.push_message(Role::System, vec![ContentBlock::Text { text }], 64, true);
    session.messages.append(&mut existing);
}

fn push_tool_result(
    session: &mut CirSession,
    estimator: &mut TokenEstimator,
    call_id: &str,
    content: &str,
    is_error: bool,
) {
    let est = estimator.estimate_text(content);
    session.push_message(
        Role::Tool,
        vec![ContentBlock::ToolResult {
            call_id: call_id.to_string(),
            content: content.to_string(),
            is_error,
            evicted: false,
        }],
        est,
        false,
    );
}

fn emit_step(
    step_tx: Option<&mpsc::UnboundedSender<AgentStepEvent>>,
    seq: &mut u64,
    thread_id: &str,
    step: usize,
    kind: AgentStepKind,
    title: impl Into<String>,
    detail: Option<String>,
) {
    let ev = AgentStepEvent {
        seq: *seq,
        thread_id: thread_id.to_string(),
        step,
        kind,
        title: title.into(),
        detail,
        timestamp_ms: unix_now_ms_u64(),
    };
    *seq += 1;
    if let Some(tx) = step_tx {
        let _ = tx.send(ev);
    }
}

fn format_tool_preview(tc: &ToolCallRecord) -> String {
    let parsed: serde_json::Value =
        serde_json::from_str(&tc.args_json).unwrap_or_else(|_| serde_json::json!({}));
    match tc.name.as_str() {
        "read_file" | "write_file" | "edit_file" => {
            let p = parsed.get("path").and_then(|v| v.as_str()).unwrap_or("?");
            format!("{}({p})", tc.name)
        }
        "run_command" => {
            let c = parsed
                .get("command")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            format!("pwsh: {}", truncate_preview(c, 120))
        }
        _ => format!("{}({})", tc.name, truncate_preview(&tc.args_json, 100)),
    }
}

fn truncate_preview(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let prefix: String = s.chars().take(max_chars).collect();
        format!("{prefix}…")
    }
}

fn unix_now_ms_u64() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
