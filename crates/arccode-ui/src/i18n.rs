//! Live Spanish / English localization for ARCcode MVP (`ES`/`EN`)
//! using real OS modifier names (`Ctrl` on Win/Linux, `Cmd` on macOS).

/// Primary OS shortcut modifier name rendered in UI labels and help screens.
pub const fn mod_key_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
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
                "Vista Limpia Zero-Chrome lista. Ingresa tu API key en Ajustes (Engranaje) para descubrir tus modelos reales o usa Ollama local."
            }
            (Self::En, "banner.empty_state") => {
                "Zero-Chrome Clean View ready. Add an API key in Settings (Gear) to discover your real models or use local Ollama."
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
            (Self::Es, "help.title") => "Guía rápida de atajos sin colisiones",
            (Self::En, "help.title") => "Zero-Collision Shortcuts Quick Guide",

            _ => "ARCcode",
        }
    }
}
