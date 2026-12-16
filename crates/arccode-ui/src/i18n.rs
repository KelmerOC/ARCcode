//! Live Spanish / English localization for ARCcode MVP (`ES`/`EN`)
//! using real OS modifier names (`Ctrl` on Win/Linux, `Cmd` on macOS).

use arccode_core::keymap::{KeyCode, KeyProfile, TargetOs, default_bindings};

/// Primary OS shortcut modifier name rendered in UI labels and help screens.
pub const fn mod_key_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
}

/// Host target OS used for formatting real keyboard shortcuts.
pub const fn host_target_os() -> TargetOs {
    if cfg!(target_os = "macos") {
        TargetOs::MacOs
    } else if cfg!(target_os = "linux") {
        TargetOs::Linux
    } else {
        TargetOs::Windows
    }
}

/// Formats the primary shortcut bound to `command_id` using real OS modifier names (`Ctrl` / `Cmd`).
pub fn format_command_shortcut(command_id: &str) -> Option<String> {
    let os = host_target_os();
    let bindings = default_bindings(KeyProfile::StandardEditor, os);
    let binding = bindings.iter().find(|b| b.command_id.0 == command_id)?;
    let chord = binding.chord;
    let mut parts: Vec<String> = Vec::new();
    if chord.effective_cmd(os) {
        parts.push(String::from("Cmd"));
    }
    if chord.effective_ctrl(os) {
        parts.push(String::from("Ctrl"));
    }
    if chord.modifiers.alt {
        parts.push(String::from("Alt"));
    }
    if chord.modifiers.shift {
        parts.push(String::from("Shift"));
    }
    let key_label = match chord.key {
        KeyCode::Char(c) => c.to_ascii_uppercase().to_string(),
        KeyCode::F(n) => format!("F{n}"),
        KeyCode::Enter => String::from("Enter"),
        KeyCode::Escape => String::from("Esc"),
        KeyCode::Backspace => String::from("Backspace"),
        KeyCode::Tab => String::from("Tab"),
        KeyCode::Up => String::from("Up"),
        KeyCode::Down => String::from("Down"),
        KeyCode::Left => String::from("Left"),
        KeyCode::Right => String::from("Right"),
        KeyCode::Space => String::from("Space"),
        KeyCode::BracketLeft => String::from("["),
        KeyCode::BracketRight => String::from("]"),
        KeyCode::Period => String::from("."),
        KeyCode::Comma => String::from(","),
        KeyCode::Digit(d) => d.to_string(),
    };
    parts.push(key_label);
    Some(parts.join("+"))
}

/// Supported UI display languages switchable at runtime without restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    Es,
    En,
}

impl Language {
    pub fn toggle(self) -> Self {
        match self {
            Self::Es => Self::En,
            Self::En => Self::Es,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Es => "ES",
            Self::En => "EN",
        }
    }

    /// Translates `key` into the active UI language.
    pub fn t(self, key: &str) -> &'static str {
        match (self, key) {
            // Work mode & header
            (Self::Es, "mode.build") => "Modo Build",
            (Self::En, "mode.build") => "Build Mode",
            (Self::Es, "mode.plan") => "Modo Plan (Solo lectura)",
            (Self::En, "mode.plan") => "Plan Mode (Read-only)",
            (Self::Es, "safety.safe") => "Modo Seguro",
            (Self::En, "safety.safe") => "Safe Mode",
            (Self::Es, "safety.turbo") => "Modo Turbo (Checkpoints)",
            (Self::En, "safety.turbo") => "Turbo Mode (Checkpoints)",
            (Self::Es, "pty.btn") => "Terminal PTY",
            (Self::En, "pty.btn") => "PTY Terminal",
            (Self::Es, "pty.focus") => "Enfocar PTY",
            (Self::En, "pty.focus") => "Focus PTY",
            (Self::Es, "pty.escape_pill") => "Salir de terminal: Shift+Esc",
            (Self::En, "pty.escape_pill") => "Exit terminal: Shift+Esc",
            (Self::Es, "pty.session_shell") => "Shell local",
            (Self::En, "pty.session_shell") => "Local Shell",
            (Self::Es, "pty.session_opencode") => "OpenCode",
            (Self::En, "pty.session_opencode") => "OpenCode",
            (Self::Es, "pty.session_claude") => "Claude",
            (Self::En, "pty.session_claude") => "Claude",
            (Self::Es, "pty.restart") => "Reiniciar",
            (Self::En, "pty.restart") => "Restart",
            (Self::Es, "diffs.btn") => "Diffs",
            (Self::En, "diffs.btn") => "Diffs",
            (Self::Es, "diffs.revert_agent") => "Revertir solo este agente",
            (Self::En, "diffs.revert_agent") => "Revert this agent only",
            (Self::Es, "diffs.empty") => "Sin cambios pendientes frente a HEAD.",
            (Self::En, "diffs.empty") => "No pending changes against HEAD.",
            (Self::Es, "estop.inspect") => "Inspeccionar cambios",
            (Self::En, "estop.inspect") => "Inspect changes",
            (Self::Es, "estop.revert") => "Revertir al último checkpoint",
            (Self::En, "estop.revert") => "Revert to last checkpoint",
            (Self::Es, "undo.btn") => "Deshacer (/undo)",
            (Self::En, "undo.btn") => "Undo (/undo)",
            (Self::Es, "new_tab") => "+ Hilo",
            (Self::En, "new_tab") => "+ Thread",
            (Self::Es, "palette.btn") => {
                if cfg!(target_os = "macos") {
                    "Paleta (Cmd+Shift+P)"
                } else {
                    "Paleta (Ctrl+Shift+P)"
                }
            }
            (Self::En, "palette.btn") => {
                if cfg!(target_os = "macos") {
                    "Palette (Cmd+Shift+P)"
                } else {
                    "Palette (Ctrl+Shift+P)"
                }
            }
            (Self::Es, "help.btn") => "Atajos (F1)",
            (Self::En, "help.btn") => "Shortcuts (F1)",

            // Context meter
            (Self::Es, "ctx.exact") => "Exacto",
            (Self::En, "ctx.exact") => "Exact",
            (Self::Es, "ctx.estimated") => "Estimado",
            (Self::En, "ctx.estimated") => "Estimated",
            (Self::Es, "ctx.cli") => "Gestionado por CLI",
            (Self::En, "ctx.cli") => "CLI Managed",

            // Chat bar
            (Self::Es, "chat.placeholder") => {
                if cfg!(target_os = "macos") {
                    "Escribe una instrucción o pregunta... (Cmd+Shift+B alterna Build/Plan)"
                } else {
                    "Escribe una instrucción o pregunta... (Ctrl+Shift+B alterna Build/Plan)"
                }
            }
            (Self::En, "chat.placeholder") => {
                if cfg!(target_os = "macos") {
                    "Write an instruction or question... (Cmd+Shift+B toggles Build/Plan)"
                } else {
                    "Write an instruction or question... (Ctrl+Shift+B toggles Build/Plan)"
                }
            }
            (Self::Es, "chat.mic_lazy") => {
                if cfg!(target_os = "macos") {
                    "Voz (Cmd+Shift+M)"
                } else {
                    "Voz (Ctrl+Shift+M)"
                }
            }
            (Self::En, "chat.mic_lazy") => {
                if cfg!(target_os = "macos") {
                    "Voice (Cmd+Shift+M)"
                } else {
                    "Voice (Ctrl+Shift+M)"
                }
            }
            (Self::Es, "chat.send") => "Enviar",
            (Self::En, "chat.send") => "Send",
            (Self::Es, "chat.stop") => "Detener",
            (Self::En, "chat.stop") => "Stop",
            (Self::Es, "chat.gear") => "Ajustes",
            (Self::En, "chat.gear") => "Settings",
            (Self::Es, "chat.thinking") => "Pensando...",
            (Self::En, "chat.thinking") => "Thinking...",

            // Contextual banners
            (Self::Es, "banner.failover") => "Relevo automático",
            (Self::En, "banner.failover") => "Automatic failover",
            (Self::Es, "banner.empty_state") => {
                "Vista Limpia Zero-Chrome lista. Ingresa tu API key en Ajustes para descubrir tus modelos reales o usa Ollama local."
            }
            (Self::En, "banner.empty_state") => {
                "Zero-Chrome Clean View ready. Add an API key in Settings to discover your real models or use local Ollama."
            }
            (Self::Es, "banner.empty_state_ready") => {
                "ARCcode listo. Escribe una instrucción abajo o abre la Terminal PTY."
            }
            (Self::En, "banner.empty_state_ready") => {
                "ARCcode ready. Type a prompt below or open the PTY Terminal."
            }

            // Approval modal (250ms dwell guard)
            (Self::Es, "approval.title") => "Aprobación requerida (Modo Seguro · guarda 250 ms)",
            (Self::En, "approval.title") => "Approval required (Safe Mode · 250 ms guard)",
            (Self::Es, "approval.approve") => "Aprobar (a)",
            (Self::En, "approval.approve") => "Approve (a)",
            (Self::Es, "approval.reject") => "Rechazar (r)",
            (Self::En, "approval.reject") => "Reject (r)",

            // Output viewer
            (Self::Es, "output.title") => "Salida del comando (ANSI limpio)",
            (Self::En, "output.title") => "Command output (clean ANSI)",

            // Settings drawer
            (Self::Es, "settings.title") => "Ajustes y Llavero del SO",
            (Self::En, "settings.title") => "Settings & OS Keyring",
            (Self::Es, "settings.language") => "Idioma:",
            (Self::En, "settings.language") => "Language:",
            (Self::Es, "settings.theme") => "Tema:",
            (Self::En, "settings.theme") => "Theme:",
            (Self::Es, "settings.provider") => "Proveedor:",
            (Self::En, "settings.provider") => "Provider:",
            (Self::Es, "settings.key_placeholder") => {
                "Pega API Key (se guarda solo en el llavero del SO)"
            }
            (Self::En, "settings.key_placeholder") => "Paste API Key (stored only in OS keyring)",
            (Self::Es, "settings.save_key") => "Guardar en Llavero",
            (Self::En, "settings.save_key") => "Save to Keyring",
            (Self::Es, "settings.ollama_url") => "URL de Ollama:",
            (Self::En, "settings.ollama_url") => "Ollama URL:",
            (Self::Es, "settings.save_ollama") => "Conectar y listar",
            (Self::En, "settings.save_ollama") => "Connect & list",
            (Self::Es, "settings.refresh_models") => "Actualizar modelos",
            (Self::En, "settings.refresh_models") => "Refresh models",
            (Self::Es, "settings.refreshing") => "Actualizando...",
            (Self::En, "settings.refreshing") => "Refreshing...",
            (Self::Es, "settings.verify_free") => "Verificar gratuitos",
            (Self::En, "settings.verify_free") => "Verify free models",
            (Self::Es, "settings.verifying_free") => "Verificando...",
            (Self::En, "settings.verifying_free") => "Verifying...",
            (Self::Es, "settings.filter_free_only") => "Solo gratuitos disponibles",
            (Self::En, "settings.filter_free_only") => "Free available only",
            (Self::Es, "settings.filter_show_all") => "Mostrar todos / versiones anteriores",
            (Self::En, "settings.filter_show_all") => "Show all / older versions",
            (Self::Es, "settings.close") => "Cerrar",
            (Self::En, "settings.close") => "Close",

            // Provider & model discovery
            (Self::Es, "provider.auto") => "Combo Auto (Tier 1)",
            (Self::En, "provider.auto") => "Auto Combo (Tier 1)",
            (Self::Es, "catalog.live") => "En vivo",
            (Self::En, "catalog.live") => "Live",
            (Self::Es, "catalog.cache") => "Caché SQLite",
            (Self::En, "catalog.cache") => "SQLite cache",
            (Self::Es, "catalog.empty") => "Sin modelos",
            (Self::En, "catalog.empty") => "No models",
            (Self::Es, "combo.apply_sub") => "Sustituir automáticamente",
            (Self::En, "combo.apply_sub") => "Auto-replace",

            // Palette & help
            (Self::Es, "palette.title") => "Paleta de Comandos",
            (Self::En, "palette.title") => "Command Palette",
            (Self::Es, "palette.search_placeholder") => "Buscar comando...",
            (Self::En, "palette.search_placeholder") => "Search command...",
            (Self::Es, "palette.empty") => "No hay comandos que coincidan.",
            (Self::En, "palette.empty") => "No matching commands.",
            (Self::Es, "help.title") => "Guía rápida de atajos sin colisiones",
            (Self::En, "help.title") => "Zero-Collision Shortcuts Quick Guide",

            _ => "ARCcode",
        }
    }

    /// Returns a clear, human-readable localized title for any command ID in `CommandRegistry`.
    pub fn command_title(self, command_id: &str) -> &'static str {
        match (self, command_id) {
            (Self::Es, "mode.toggle_build_plan") => "Alternar modo Build / Plan",
            (Self::En, "mode.toggle_build_plan") => "Toggle Build / Plan mode",
            (Self::Es, "agent.toggle_mode") => "Alternar modo Seguro / Turbo",
            (Self::En, "agent.toggle_mode") => "Toggle Safe / Turbo mode",
            (Self::Es, "command.palette") => "Abrir Paleta de Comandos",
            (Self::En, "command.palette") => "Open Command Palette",
            (Self::Es, "model.picker") => "Seleccionar modelo activo",
            (Self::En, "model.picker") => "Select active model",
            (Self::Es, "models.refresh") => "Actualizar modelos de proveedores",
            (Self::En, "models.refresh") => "Refresh provider models",
            (Self::Es, "models.verify_free") => "Verificar modelos gratuitos",
            (Self::En, "models.verify_free") => "Verify free models",
            (Self::Es, "combo.apply_substitutions") => "Aplicar sustituciones en combos",
            (Self::En, "combo.apply_substitutions") => "Apply combo substitutions",
            (Self::Es, "sidebar.toggle") => "Mostrar u ocultar barra lateral",
            (Self::En, "sidebar.toggle") => "Toggle sidebar",
            (Self::Es, "thread.new") => "Nuevo hilo de conversación",
            (Self::En, "thread.new") => "New conversation thread",
            (Self::Es, "thread.close") => "Cerrar hilo actual",
            (Self::En, "thread.close") => "Close current thread",
            (Self::Es, "thread.next") => "Ir al hilo siguiente",
            (Self::En, "thread.next") => "Switch to next thread",
            (Self::Es, "thread.prev") => "Ir al hilo anterior",
            (Self::En, "thread.prev") => "Switch to previous thread",
            (Self::Es, "chat.focus") => "Enfocar caja de chat",
            (Self::En, "chat.focus") => "Focus chat input",
            (Self::Es, "chat.send") => "Enviar mensaje",
            (Self::En, "chat.send") => "Send message",
            (Self::Es, "search.history") => "Buscar en historial",
            (Self::En, "search.history") => "Search history",
            (Self::Es, "agent.stop_current") => "Detener agente actual",
            (Self::En, "agent.stop_current") => "Stop current agent",
            (Self::Es, "agent.emergency_stop") => "Parada de Emergencia total",
            (Self::En, "agent.emergency_stop") => "Full Emergency Stop",
            (Self::Es, "approvals.focus") => "Enfocar cola de aprobaciones",
            (Self::En, "approvals.focus") => "Focus approvals queue",
            (Self::Es, "ui.toggle_density_mode") => "Alternar densidad de interfaz",
            (Self::En, "ui.toggle_density_mode") => "Toggle UI density mode",
            (Self::Es, "settings.open") => "Abrir Ajustes y Llavero del SO",
            (Self::En, "settings.open") => "Open Settings & OS Keyring",
            (Self::Es, "help.shortcuts") => "Mostrar guía de atajos",
            (Self::En, "help.shortcuts") => "Show shortcuts guide",
            (Self::Es, "layout.leader") => "Comandos de diseño",
            (Self::En, "layout.leader") => "Layout commands",
            (Self::Es, "terminal.exit_focus") => "Salir del foco de terminal",
            (Self::En, "terminal.exit_focus") => "Exit terminal focus",
            (Self::Es, "terminal.toggle") => "Mostrar u ocultar Terminal PTY",
            (Self::En, "terminal.toggle") => "Toggle PTY Terminal",
            (Self::Es, "diffs.toggle") => "Mostrar u ocultar Diffs",
            (Self::En, "diffs.toggle") => "Toggle Diffs panel",
            (Self::Es, "diffs.revert_agent") => "Revertir cambios de este agente",
            (Self::En, "diffs.revert_agent") => "Revert changes for this agent",
            (Self::Es, "chat.undo") => "Deshacer último turno (/undo)",
            (Self::En, "chat.undo") => "Undo last turn (/undo)",
            (Self::Es, "chat.redo") => "Rehacer turno (/redo)",
            (Self::En, "chat.redo") => "Redo turn (/redo)",
            (Self::Es, "mode.toggle_turbo") => "Alternar Modo Turbo (Checkpoints)",
            (Self::En, "mode.toggle_turbo") => "Toggle Turbo Mode (Checkpoints)",
            (Self::Es, "cli.launch_pilot") => "Abrir OpenCode en Terminal PTY",
            (Self::En, "cli.launch_pilot") => "Open OpenCode in PTY Terminal",
            (Self::Es, _) => "Ejecutar comando",
            (Self::En, _) => "Run command",
        }
    }
}
