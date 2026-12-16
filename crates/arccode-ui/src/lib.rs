//! Interchangeable `iced 0.14.0` UI shell for ARCcode (`ADR-002` / `ADR-005`).
//!
//! Communicates exclusively via [`arccode_core::CommandInvocation`] and
//! [`arccode_core::UiEvent`] without coupling to runtime internals.

pub mod app;
pub mod i18n;
pub mod themes;
pub mod views;
pub mod widgets;

use arccode_core::{APP_NAME, CommandId, CommandInvocation};

/// Baseline shell configuration for ARCcode initialization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiShellConfig {
    /// Window title displayed by the desktop shell.
    pub title: String,
    /// Identifier of the active JSON theme pack.
    pub initial_theme_name: String,
}

impl Default for UiShellConfig {
    fn default() -> Self {
        Self {
            title: String::from(APP_NAME),
            initial_theme_name: String::from("zero-chrome-dark"),
        }
    }
}

impl UiShellConfig {
    /// Maps the initial shell theme configuration to an `iced::Theme`.
    pub fn default_iced_theme(&self) -> iced::Theme {
        match self.initial_theme_name.as_str() {
            "light" | "editorial-light" => themes::ThemeChoice::LightEditorial.to_iced_theme(),
            "oled-black" => themes::ThemeChoice::OledBlack.to_iced_theme(),
            _ => themes::ThemeChoice::DarkZeroChrome.to_iced_theme(),
        }
    }

    /// Builds a baseline [`CommandInvocation`] to verify UI ↔ Core wiring.
    pub fn ping_command() -> CommandInvocation {
        CommandInvocation {
            id: CommandId::new("system.ping"),
            args: serde_json::json!({ "phase": "F1" }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{ArcCodeApp, Message};
    use crate::i18n::Language;
    use crate::themes::ThemeChoice;
    use arccode_core::commands::{FocusZone, WorkMode};
    use arccode_core::keymap::{
        KeyCode, KeyModifiers, KeyProfile, TargetOs, default_bindings, resolve_key_event,
    };
    use arccode_core::ui_utils::{WCAG_AA_TEXT_MIN, WCAG_AA_UI_MIN, contrast_ratio};
    use arccode_core::{CommandId, UiEvent};

    #[test]
    fn ui_shell_defaults_and_iced_theme_work_headless() {
        let cfg = UiShellConfig::default();
        assert_eq!(cfg.title, "ARCcode");
        let _theme = cfg.default_iced_theme();

        let cmd = UiShellConfig::ping_command();
        assert_eq!(cmd.id.0, "system.ping");
    }

    #[test]
    fn lazy_tabs_keep_inactive_tabs_unbuilt_for_12_saved_tabs() {
        let mut app = ArcCodeApp::new_with_saved_tabs(12);
        assert_eq!(app.tabs.len(), 12);
        assert_eq!(app.count_unbuilt_tabs(), 11);
        assert!(app.tabs[0].state.is_built());
        assert!(!app.tabs[5].state.is_built());

        let _ = app.update(Message::SelectTab(5));
        assert!(app.tabs[5].state.is_built());
        assert_eq!(app.count_unbuilt_tabs(), 10);
    }

    #[test]
    fn themes_pass_wcag_aa_contrast_with_ink_nudge_including_oled_black() {
        for choice in ThemeChoice::ALL {
            let pack = choice.theme_pack();
            assert!(contrast_ratio(pack.ui.text_primary, pack.ui.background) >= WCAG_AA_TEXT_MIN);
            assert!(contrast_ratio(pack.ui.text_muted, pack.ui.surface) >= WCAG_AA_TEXT_MIN);
            assert!(contrast_ratio(pack.ui.accent, pack.ui.surface) >= WCAG_AA_UI_MIN);
            let _iced_theme = choice.to_iced_theme();
        }
        let oled = ThemeChoice::OledBlack.theme_pack();
        assert_eq!(oled.ui.background, arccode_core::ui_utils::Rgb::BLACK);
    }

    #[test]
    fn i18n_switches_es_en_live() {
        let mut app = ArcCodeApp::default();
        assert_eq!(app.lang, Language::Es);
        assert_eq!(app.lang.t("mode.plan"), "Modo Plan (Solo lectura)");

        let _ = app.update(Message::ToggleLanguage);
        assert_eq!(app.lang, Language::En);
        assert_eq!(app.lang.t("mode.plan"), "Plan Mode (Read-only)");
    }

    #[test]
    fn keyboard_only_flow_toggles_build_plan_palette_and_approval_guard() {
        let mut app = ArcCodeApp::default();
        let bindings = default_bindings(KeyProfile::StandardEditor, TargetOs::Windows);

        // Mod+Shift+B toggles Build <-> Plan
        let mod_shift_b = arccode_core::keymap::KeyChord {
            modifiers: KeyModifiers {
                mod_key: true,
                ctrl: false,
                alt: false,
                shift: true,
            },
            key: KeyCode::Char('b'),
        };
        let cmd_mode = resolve_key_event(&bindings, FocusZone::ChatInput, &mod_shift_b, true)
            .expect("Mod+Shift+B resolves");
        assert_eq!(cmd_mode, CommandId::new("mode.toggle_build_plan"));
        let _ = app.apply_command_id(&cmd_mode, 1_000);
        assert_eq!(app.active_tab().work_mode, WorkMode::Plan);

        // Mod+Shift+P opens command palette
        let mod_shift_p = arccode_core::keymap::KeyChord {
            modifiers: KeyModifiers {
                mod_key: true,
                ctrl: false,
                alt: false,
                shift: true,
            },
            key: KeyCode::Char('p'),
        };
        let cmd_pal = resolve_key_event(&bindings, FocusZone::Global, &mod_shift_p, false)
            .expect("Mod+Shift+P resolves");
        let _ = app.apply_command_id(&cmd_pal, 1_100);
        assert!(app.show_palette);

        // Approval prompt rejects keypress before 250ms and accepts at >= 250ms
        let _ = app.update(Message::RuntimeEvent(UiEvent::ApprovalRequested {
            request_id: String::from("req-1"),
            thread_id: String::from("thread-1"),
            command_preview: String::from("git status"),
            is_write_action: false,
        }));
        let shown_at = app
            .pending_approval
            .as_ref()
            .expect("pending approval")
            .shown_at_ms;
        let _ = app.try_decide_approval("req-1", true, shown_at + 100);
        assert!(app.pending_approval.is_some());

        let _ = app.try_decide_approval("req-1", true, shown_at + 300);
        assert!(app.pending_approval.is_none());
    }
}
