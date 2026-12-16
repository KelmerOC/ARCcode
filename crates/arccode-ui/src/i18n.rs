//! Live Spanish / English localization for ARCcode MVP (`ES`/`EN`).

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
            (Self::Es, "new_tab") => "+ Hilo",
            (Self::En, "new_tab") => "+ Thread",
            (Self::Es, "palette.btn") => "Paleta (Ctrl+Shift+P)",
            (Self::En, "palette.btn") => "Palette (Mod+Shift+P)",
            (Self::Es, "help.btn") => "Atajos (F1)",
            (Self::En, "help.btn") => "Shortcuts (F1)",

            // Context meter
            (Self::Es, "ctx.exact") => "Exacto",
            (Self::En, "ctx.exact") => "Exact",
            (Self::Es, "ctx.estimated") => "Estimado",
            (Self::En, "ctx.estimated") => "Estimated",
            (Self::Es, "ctx.cli") => "Gestionado por CLI",
            (Self::En, "ctx.cli") => "CLI Managed",

            // Chat bar (strictly <= 4 always-visible controls)
            (Self::Es, "chat.placeholder") => {
                "Escribe una instrucción o pregunta... (Mod+Shift+B alterna Build/Plan)"
            }
            (Self::En, "chat.placeholder") => {
                "Write an instruction or question... (Mod+Shift+B toggles Build/Plan)"
            }
            (Self::Es, "chat.mic_lazy") => "Voz (F3)",
            (Self::En, "chat.mic_lazy") => "Voice (F3)",
            (Self::Es, "chat.send") => "Enviar",
            (Self::En, "chat.send") => "Send",
            (Self::Es, "chat.stop") => "Detener",
            (Self::En, "chat.stop") => "Stop",
            (Self::Es, "chat.gear") => "Ajustes",
            (Self::En, "chat.gear") => "Settings",

            // Contextual banners
            (Self::Es, "banner.failover") => "Relevo automático",
            (Self::En, "banner.failover") => "Automatic failover",
            (Self::Es, "banner.empty_state") => {
                "Vista Limpia Zero-Chrome lista. Conecta una API key en Ajustes (Engranaje) o usa Ollama local offline."
            }
            (Self::En, "banner.empty_state") => {
                "Zero-Chrome Clean View ready. Add an API key in Settings (Gear) or use offline local Ollama."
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
            (Self::Es, "settings.key_placeholder") => {
                "Pega API Key (se guarda solo en el llavero del SO)"
            }
            (Self::En, "settings.key_placeholder") => "Paste API Key (stored only in OS keyring)",
            (Self::Es, "settings.save_key") => "Guardar en Llavero",
            (Self::En, "settings.save_key") => "Save to Keyring",
            (Self::Es, "settings.close") => "Cerrar",
            (Self::En, "settings.close") => "Close",

            // Palette & help
            (Self::Es, "palette.title") => "Paleta de Comandos",
            (Self::En, "palette.title") => "Command Palette",
            (Self::Es, "help.title") => "Guía rápida de atajos sin colisiones",
            (Self::En, "help.title") => "Zero-Collision Shortcuts Quick Guide",

            _ => "ARCcode",
        }
    }
}
