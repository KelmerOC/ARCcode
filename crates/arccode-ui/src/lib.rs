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

            let plan_tokens = pack.mode_plan_tokens();
            let build_tokens = pack.mode_build_tokens();
            assert!(
                contrast_ratio(plan_tokens.text, plan_tokens.background) >= WCAG_AA_TEXT_MIN,
                "Modo Plan contrast must meet WCAG AA for {:?}",
                choice
            );
            assert!(
                contrast_ratio(build_tokens.text, build_tokens.background) >= WCAG_AA_TEXT_MIN,
                "Modo Build contrast must meet WCAG AA for {:?}",
                choice
            );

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

    #[test]
    fn ui_provider_selector_filters_paid_and_non_chat_and_reacts_to_paid_override_and_combo_warnings()
     {
        use crate::app::ProviderChoice;
        use arccode_core::guard::ModelCapabilities;
        use arccode_core::model_discovery::{
            CatalogSource, ComboSubstitutionWarning, DiscoveredModel, ModelModality,
            ModelPricingTier, PROVIDER_AI_STUDIO, ProviderCatalogSnapshot,
        };

        let mut app = ArcCodeApp::default();
        assert!(app.filter_free_only);
        assert!(!app.filter_show_non_chat);

        let _ = app.update(Message::SelectProvider(ProviderChoice::AiStudio));
        let snapshot = ProviderCatalogSnapshot {
            provider_id: String::from(PROVIDER_AI_STUDIO),
            models: vec![
                DiscoveredModel {
                    provider_id: String::from(PROVIDER_AI_STUDIO),
                    model_id: String::from("gemini-flash-latest"),
                    display_name: String::from("Gemini Flash Latest"),
                    pricing: ModelPricingTier::FreeCandidate,
                    modality: ModelModality::ChatCode,
                    is_auto_alias: true,
                    is_legacy_or_snapshot: false,
                    capabilities: ModelCapabilities {
                        max_context_tokens: 1_000_000,
                        effective_tpm_cap: None,
                        supports_tools: true,
                        supports_json_schema: true,
                        supports_vision: true,
                    },
                    max_output_tokens: None,
                    input_cost_per_m: 0.0,
                    output_cost_per_m: 0.0,
                    verified_free: false,
                    paid_override_reason: None,
                    probe_failure_reason: None,
                },
                DiscoveredModel {
                    provider_id: String::from(PROVIDER_AI_STUDIO),
                    model_id: String::from("gemini-4-carbon"),
                    display_name: String::from("Gemini 4 Carbon"),
                    pricing: ModelPricingTier::FreeCandidate,
                    modality: ModelModality::ChatCode,
                    is_auto_alias: false,
                    is_legacy_or_snapshot: false,
                    capabilities: ModelCapabilities {
                        max_context_tokens: 2_000_000,
                        effective_tpm_cap: None,
                        supports_tools: true,
                        supports_json_schema: true,
                        supports_vision: true,
                    },
                    max_output_tokens: None,
                    input_cost_per_m: 0.0,
                    output_cost_per_m: 0.0,
                    verified_free: false,
                    paid_override_reason: None,
                    probe_failure_reason: None,
                },
                DiscoveredModel {
                    provider_id: String::from(PROVIDER_AI_STUDIO),
                    model_id: String::from("nano-banana-pro"),
                    display_name: String::from("Nano Banana Pro"),
                    pricing: ModelPricingTier::FreeCandidate,
                    modality: ModelModality::ImageGeneration,
                    is_auto_alias: false,
                    is_legacy_or_snapshot: false,
                    capabilities: ModelCapabilities {
                        max_context_tokens: 32_768,
                        effective_tpm_cap: None,
                        supports_tools: false,
                        supports_json_schema: false,
                        supports_vision: false,
                    },
                    max_output_tokens: None,
                    input_cost_per_m: 0.0,
                    output_cost_per_m: 0.0,
                    verified_free: false,
                    paid_override_reason: None,
                    probe_failure_reason: None,
                },
            ],
            updated_at_ms: 10_000,
            source: CatalogSource::Live,
            stale: false,
            last_error: None,
        };
        let _ = app.update(Message::RuntimeEvent(UiEvent::CatalogUpdated { snapshot }));

        // `nano-banana-pro` hidden by default.
        assert_eq!(app.model_options.len(), 2);
        assert!(app.model_options[0].label.contains("★ gemini-flash-latest"));

        // Selecting `gemini-4-carbon` and receiving ModelMarkedPaidOnly drops it from free options.
        app.selected_model = String::from("gemini-4-carbon");
        let _ = app.update(Message::RuntimeEvent(UiEvent::ModelMarkedPaidOnly {
            provider_id: String::from(PROVIDER_AI_STUDIO),
            model_id: String::from("gemini-4-carbon"),
            reason: String::from("limit: 0"),
        }));
        assert_eq!(app.model_options.len(), 1);
        assert_eq!(app.selected_model, "gemini-flash-latest");

        // Toggling `free_only` off brings back `gemini-4-carbon`.
        let _ = app.update(Message::ToggleFreeOnlyFilter);
        assert_eq!(app.model_options.len(), 2);

        // Toggling advanced non-chat filter reveals `nano-banana-pro`.
        let _ = app.update(Message::ToggleShowNonChatFilter);
        assert_eq!(app.model_options.len(), 3);

        // Combo health warning is stored cleanly.
        let _ = app.update(Message::RuntimeEvent(UiEvent::ComboHealthWarnings {
            warnings: vec![ComboSubstitutionWarning {
                combo_id: String::from("tier1-free"),
                provider_id: String::from(PROVIDER_AI_STUDIO),
                old_model_id: String::from("gemini-2.5-flash"),
                suggested_model_id: String::from("gemini-flash-latest"),
                reason: String::from("Modelo retirado"),
            }],
        }));
        assert_eq!(app.combo_warnings.len(), 1);
    }

    #[test]
    fn ui_starts_with_zero_phantom_models_never_hangs_on_send_and_uses_real_shortcuts() {
        use arccode_core::model_discovery::ALL_TIER1_PROVIDERS;
        use arccode_core::ui_utils::TabState;
        use iced::widget::text_editor;

        let mut app = ArcCodeApp::default();
        for pid in ALL_TIER1_PROVIDERS {
            assert!(
                app.visible_models_for(pid).is_empty(),
                "provider {pid} must start with 0 phantom models"
            );
        }

        // Sending without configured providers must NOT leave is_streaming/is_thinking hanging.
        let _ = app.update(Message::EditorAction(text_editor::Action::Edit(
            text_editor::Edit::Insert('h'),
        )));
        let _ = app.update(Message::EditorAction(text_editor::Action::Edit(
            text_editor::Edit::Insert('i'),
        )));
        let _ = app.update(Message::SendPrompt);
        assert!(!app.is_streaming);
        assert!(
            app.notice_banner.is_none(),
            "error must not duplicate into notice_banner"
        );
        if let TabState::Built(built) = &app.active_tab().state {
            assert!(!built.is_thinking);
            assert_eq!(built.messages.len(), 2);
            assert!(built.messages[1].is_error);
            assert!(!built.messages[1].body.contains("Failed("));
        } else {
            panic!("active tab must be built");
        }

        // Runtime ErrorOccurred always clears thinking/streaming and appends visible error card without duplicating in bottom bar.
        if let TabState::Built(built) = &mut app.active_tab_mut().state {
            built.is_thinking = true;
        }
        app.is_streaming = true;
        app.notice_banner = Some(String::from("Aviso previo"));
        let _ = app.update(Message::RuntimeEvent(UiEvent::ErrorOccurred {
            thread_id: Some(app.active_tab().id.clone()),
            message: String::from("Cuota temporal 429 agotada"),
        }));
        assert!(!app.is_streaming);
        assert!(
            app.notice_banner.is_none(),
            "thread error must not duplicate in bottom notice_banner"
        );
        if let TabState::Built(built) = &app.active_tab().state {
            assert!(!built.is_thinking);
            assert!(built.messages.last().expect("error card").is_error);
        }

        // Zero literal `Mod+` or `Voz (F3)` across UI labels and help text.
        for lang in [Language::Es, Language::En] {
            for key in [
                "palette.btn",
                "chat.placeholder",
                "chat.mic_lazy",
                "help.btn",
            ] {
                let txt = lang.t(key);
                assert!(!txt.contains("Mod+"), "literal Mod+ in {key}: {txt}");
                assert!(!txt.contains("F3"), "obsolete F3 label in {key}: {txt}");
            }
        }
        let (h1, h2) = crate::views::clean_chat::help_shortcut_lines();
        assert!(!h1.contains("Mod+"));
        assert!(!h2.contains("Mod+"));
    }

    #[test]
    fn markdown_parser_handles_headings_bold_lists_and_code_blocks() {
        use crate::widgets::markdown_view::{InlineSpan, MarkdownBlock, parse_markdown_blocks};

        let sample = "# Título\n\nTexto con **negrita** y `codigo`.\n\n- Primer *punto*\n\n```rust\nfn main() {}\n```";
        let blocks = parse_markdown_blocks(sample);
        assert_eq!(blocks.len(), 4);
        assert!(matches!(blocks[0], MarkdownBlock::Heading { level: 1, .. }));
        assert_eq!(
            blocks[1],
            MarkdownBlock::Paragraph {
                spans: vec![
                    InlineSpan::Plain(String::from("Texto con ")),
                    InlineSpan::Bold(String::from("negrita")),
                    InlineSpan::Plain(String::from(" y ")),
                    InlineSpan::Code(String::from("codigo")),
                    InlineSpan::Plain(String::from(".")),
                ]
            }
        );
        assert!(matches!(blocks[2], MarkdownBlock::BulletItem { .. }));
        assert_eq!(
            blocks[3],
            MarkdownBlock::CodeBlock {
                language: Some(String::from("rust")),
                code: String::from("fn main() {}"),
            }
        );
    }

    #[test]
    fn ui_normalizes_old_alphabetical_catalog_formats_verified_labels_and_builds_settings_view() {
        use crate::app::{ProviderChoice, format_model_option};
        use arccode_core::guard::ModelCapabilities;
        use arccode_core::model_discovery::{
            CatalogSource, DiscoveredModel, ModelModality, ModelPricingTier, PROVIDER_AI_STUDIO,
            ProviderCatalogSnapshot,
        };

        let mut app = ArcCodeApp::default();
        let _ = app.update(Message::SelectProvider(ProviderChoice::AiStudio));

        let mk_raw =
            |model_id: &str, pricing: ModelPricingTier, verified_free: bool| DiscoveredModel {
                provider_id: String::from(PROVIDER_AI_STUDIO),
                model_id: model_id.to_string(),
                display_name: model_id.to_string(),
                pricing,
                modality: ModelModality::ChatCode,
                is_auto_alias: false,
                is_legacy_or_snapshot: false,
                capabilities: ModelCapabilities {
                    max_context_tokens: 1_000_000,
                    effective_tpm_cap: None,
                    supports_tools: true,
                    supports_json_schema: true,
                    supports_vision: true,
                },
                max_output_tokens: None,
                input_cost_per_m: 0.0,
                output_cost_per_m: 0.0,
                verified_free,
                paid_override_reason: None,
                probe_failure_reason: None,
            };

        let snapshot = ProviderCatalogSnapshot {
            provider_id: String::from(PROVIDER_AI_STUDIO),
            models: vec![
                mk_raw(
                    "antigravity-preview-latest",
                    ModelPricingTier::FreeCandidate,
                    false,
                ),
                mk_raw(
                    "deep-research-pro-preview-12-2025",
                    ModelPricingTier::FreeCandidate,
                    false,
                ),
                mk_raw("gemini-2.5-flash", ModelPricingTier::FreeCandidate, false),
                mk_raw("gemini-4-carbon", ModelPricingTier::PaidOnly, false),
                mk_raw("gemini-flash-latest", ModelPricingTier::FreeConfirmed, true),
            ],
            updated_at_ms: 10_000,
            source: CatalogSource::SqliteCache,
            stale: false,
            last_error: None,
        };

        let _ = app.update(Message::RuntimeEvent(UiEvent::CatalogUpdated { snapshot }));
        assert_eq!(app.model_options.len(), 2);
        assert_eq!(app.model_options[0].model_id, "gemini-flash-latest");
        assert!(app.model_options[0].label.contains("✓ Gratis"));
        assert_eq!(app.model_options[1].model_id, "antigravity-preview-latest");

        // Live ModelProbeDegraded moves the failed model to the bottom with `✕`.
        let _ = app.update(Message::RuntimeEvent(UiEvent::ModelProbeDegraded {
            provider_id: String::from(PROVIDER_AI_STUDIO),
            model_id: String::from("gemini-flash-latest"),
            short_tag: String::from("Timeout 20s"),
            reason: String::from("La sonda excedió 20 segundos"),
        }));
        assert_eq!(app.model_options[0].model_id, "antigravity-preview-latest");
        assert_eq!(app.model_options[1].model_id, "gemini-flash-latest");
        assert!(app.model_options[1].label.contains("✕ Timeout 20s"));

        let paid_label = format_model_option(&mk_raw(
            "gemini-4-carbon",
            ModelPricingTier::PaidOnly,
            false,
        ));
        assert!(paid_label.contains("Solo pago"));

        // Verification status tracks progress and clears cleanly when finished.
        let _ = app.update(Message::RuntimeEvent(UiEvent::FreeVerificationStatus {
            provider_id: String::from(PROVIDER_AI_STUDIO),
            in_progress: true,
            checked: 2,
            total: 5,
            verified_free: 1,
            marked_paid: 1,
        }));
        assert_eq!(
            app.verifying_status.get(PROVIDER_AI_STUDIO).copied(),
            Some((2, 5))
        );

        // Settings drawer builds cleanly across all 4 providers and ES/EN without panic.
        app.show_settings = true;
        for lang in [Language::Es, Language::En] {
            app.lang = lang;
            assert!(!lang.t("settings.verify_free").contains("ARCcode"));
            assert!(!lang.t("settings.verifying_free").contains("ARCcode"));
            for provider in ProviderChoice::ALL_SETTINGS {
                app.settings_provider = provider;
                let _element = app.view();
            }
        }
    }

    #[test]
    fn pty_focus_passes_through_vim_keys_escapes_with_shift_esc_and_emergency_stops() {
        use arccode_core::agent_detect::CliHonestyMatrix;
        use arccode_core::commands::ExecutionMode;
        use arccode_core::sandbox::{CliAdapterInfo, DiffNumstatEntry, TerminalSnapshot};
        use iced::keyboard::{self, Modifiers, key::Named};

        let mut app = ArcCodeApp::default();
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(32);
        app.runtime_tx = Some(cmd_tx);

        // Focus PTY
        let _ = app.update(Message::ToggleTerminal);
        assert!(app.show_terminal);
        assert!(app.terminal_focused);

        // Ctrl+C, Esc, Tab, and F1..F4 pass strictly to PTY (`terminal.input`) without hijacking!
        let _ = app.handle_raw_key_press(
            &keyboard::Key::Character("c".into()),
            Modifiers::CTRL,
            None,
            true,
        );
        let _ = app.handle_raw_key_press(
            &keyboard::Key::Named(Named::Escape),
            Modifiers::empty(),
            None,
            true,
        );
        let _ = app.handle_raw_key_press(
            &keyboard::Key::Named(Named::Tab),
            Modifiers::empty(),
            None,
            true,
        );
        let _ = app.handle_raw_key_press(
            &keyboard::Key::Named(Named::F1),
            Modifiers::empty(),
            None,
            true,
        );
        let _ = app.handle_raw_key_press(
            &keyboard::Key::Named(Named::F4),
            Modifiers::empty(),
            None,
            true,
        );

        let mut pty_inputs = Vec::new();
        while let Ok(cmd) = cmd_rx.try_recv() {
            if cmd.id.0 == "terminal.input" {
                pty_inputs.push(
                    cmd.args
                        .get("data")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                );
            }
        }
        assert_eq!(pty_inputs, vec!["\x03", "\x1b", "\t", "\x1bOP", "\x1bOS"]);

        // IME Preedit & Commit inside focused PTY
        let _ = app.update(Message::PtyImePreedit(Some(String::from("á"))));
        assert_eq!(app.ime_preedit.as_deref(), Some("á"));
        let _ = app.update(Message::PtyImeCommit(String::from("á")));
        assert!(app.ime_preedit.is_none());
        let ime_cmd = cmd_rx.try_recv().expect("ime commit sent to PTY");
        assert_eq!(ime_cmd.id.0, "terminal.input");
        assert_eq!(ime_cmd.args["data"], "á");

        // Mod+Shift+Backspace triggers Emergency Stop EVEN WHILE PTY IS FOCUSED!
        let _ = app.handle_raw_key_press(
            &keyboard::Key::Named(Named::Backspace),
            Modifiers::COMMAND | Modifiers::SHIFT,
            None,
            true,
        );
        let mut saw_estop = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            if cmd.id.0 == "agent.emergency_stop" {
                saw_estop = true;
            }
        }
        assert!(
            saw_estop,
            "Mod+Shift+Backspace must fire Emergency Stop from PTY"
        );

        let _ = app.update(Message::RuntimeEvent(UiEvent::EmergencyStopped {
            cancelled_approvals: 0,
        }));
        assert!(app.emergency_recovery_visible);
        assert!(!app.terminal_focused);

        // Shift+Esc exits PTY focus cleanly
        let _ = app.update(Message::FocusTerminal);
        assert!(app.terminal_focused);
        let _ = app.handle_raw_key_press(
            &keyboard::Key::Named(Named::Escape),
            Modifiers::SHIFT,
            None,
            true,
        );
        assert!(!app.terminal_focused);

        // Turbo toggle, TerminalSnapshot, DiffViewer, and CLI Honesty Matrix render cleanly
        let _ = app.update(Message::ToggleTurboMode);
        assert_eq!(app.execution_mode, ExecutionMode::Turbo);
        let _ = app.update(Message::RuntimeEvent(UiEvent::TerminalSnapshotUpdated {
            snapshot: TerminalSnapshot {
                pane_id: String::from("main-pty"),
                cols: 80,
                rows: 24,
                lines: vec![String::from("ARCCODE_ENV=1 ready")],
                styled_rows: Vec::new(),
                cursor_col: 0,
                cursor_row: 1,
                app_cursor_mode: false,
                alt_screen: false,
                cursor_visible: true,
                title: String::from("ARCcode PTY"),
                content_seq: 2,
                arccode_env_active: true,
            },
        }));
        app.show_diffs = true;
        let _ = app.update(Message::RuntimeEvent(UiEvent::DiffSummaryUpdated {
            agent_id: String::from("agent-1"),
            entries: vec![DiffNumstatEntry {
                path: String::from("src/lib.rs"),
                added: 4,
                deleted: 1,
                is_binary: false,
            }],
        }));
        app.show_settings = true;
        let _ = app.update(Message::RuntimeEvent(UiEvent::CliAdaptersStatus {
            adapters: vec![CliAdapterInfo {
                cli_id: String::from("claude"),
                binary_name: String::from("claude"),
                available: false,
                binary_path: None,
                auth_mode: String::from("Proxy axum"),
                honesty: CliHonestyMatrix {
                    cli_id: String::from("claude"),
                    managed_by_cli_label: String::from("Gestionado por CLI (Claude Code)"),
                    mid_turn_failover_supported: false,
                    context_metering_label: String::from("Gestionado por CLI"),
                    approval_support_label: String::from("PTY"),
                    pause_behavior_label: String::from("Attach"),
                    worktree_revert_supported: true,
                    auth_isolation_note: String::from("Proxy axum 127.0.0.1"),
                },
            }],
        }));
        let _view = app.view();
    }

    #[test]
    fn pty_keyboard_mapping_handles_ctrl_c_variants_arrows_decckm_and_passthrough() {
        use crate::widgets::terminal::pty_key_to_bytes;
        use iced::keyboard::{self, Modifiers, key::Named};

        // Ctrl+C via Modifiers::CTRL + 'c' AND via translated Windows control char '\u{3}'
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Character("c".into()),
                Modifiers::CTRL,
                false
            ),
            Some(vec![0x03])
        );
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Character("\u{3}".into()),
                Modifiers::empty(),
                false
            ),
            Some(vec![0x03])
        );
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Character("\u{4}".into()),
                Modifiers::empty(),
                false
            ),
            Some(vec![0x04])
        );
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Character("\u{c}".into()),
                Modifiers::empty(),
                false
            ),
            Some(vec![0x0c])
        );
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Character("\u{10}".into()),
                Modifiers::empty(),
                false
            ),
            Some(vec![0x10])
        );

        // Navigation, Enter, Backspace, Tab, Shift+Tab, Escape, Delete, PageUp/PageDown
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Named(Named::Enter),
                Modifiers::empty(),
                false
            ),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Named(Named::Backspace),
                Modifiers::empty(),
                false
            ),
            Some(vec![0x7f])
        );
        assert_eq!(
            pty_key_to_bytes(&keyboard::Key::Named(Named::Tab), Modifiers::empty(), false),
            Some(b"\t".to_vec())
        );
        assert_eq!(
            pty_key_to_bytes(&keyboard::Key::Named(Named::Tab), Modifiers::SHIFT, false),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Named(Named::Escape),
                Modifiers::empty(),
                false
            ),
            Some(vec![0x1b])
        );
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Named(Named::Delete),
                Modifiers::empty(),
                false
            ),
            Some(b"\x1b[3~".to_vec())
        );
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Named(Named::PageUp),
                Modifiers::empty(),
                false
            ),
            Some(b"\x1b[5~".to_vec())
        );
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Named(Named::PageDown),
                Modifiers::empty(),
                false
            ),
            Some(b"\x1b[6~".to_vec())
        );

        // Normal cursor mode vs DECCKM (application cursor mode)
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Named(Named::ArrowUp),
                Modifiers::empty(),
                false
            ),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Named(Named::ArrowUp),
                Modifiers::empty(),
                true
            ),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            pty_key_to_bytes(
                &keyboard::Key::Named(Named::Home),
                Modifiers::empty(),
                false
            ),
            Some(b"\x1b[H".to_vec())
        );
        assert_eq!(
            pty_key_to_bytes(&keyboard::Key::Named(Named::End), Modifiers::empty(), true),
            Some(b"\x1bOF".to_vec())
        );

        // Strict PTY pass-through: Ctrl+Shift+P and Ctrl+C ('c' and '\u{3}') go to PTY;
        // only Shift+Esc and Ctrl+Shift+Backspace are intercepted outside PTY.
        let mut app = ArcCodeApp::default();
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(16);
        app.runtime_tx = Some(cmd_tx);
        let _ = app.update(Message::FocusTerminal);
        assert!(app.terminal_focused);

        let _ = app.handle_raw_key_press(
            &keyboard::Key::Character("p".into()),
            Modifiers::CTRL | Modifiers::SHIFT,
            None,
            false,
        );
        assert!(!app.show_palette, "Ctrl+Shift+P must pass through to PTY");

        let _ = app.handle_raw_key_press(
            &keyboard::Key::Character("c".into()),
            Modifiers::CTRL,
            Some("\u{3}"),
            false,
        );
        let _ = app.handle_raw_key_press(
            &keyboard::Key::Character("\u{3}".into()),
            Modifiers::empty(),
            Some("\u{3}"),
            false,
        );
        let mut pty_bytes = Vec::new();
        while let Ok(cmd) = cmd_rx.try_recv() {
            if cmd.id.0 == "terminal.input" {
                pty_bytes.push(cmd.args["data"].as_str().unwrap_or("").to_string());
            }
        }
        assert_eq!(pty_bytes.len(), 3);
        assert_eq!(pty_bytes[1], "\u{3}");
        assert_eq!(pty_bytes[2], "\u{3}");
    }

    #[test]
    fn terminal_dynamic_grid_and_ansi_256_rgb_inverse_colors_work() {
        use crate::widgets::terminal::{compute_terminal_grid_size, resolve_terminal_color};
        use arccode_core::sandbox::TerminalColor;
        use arccode_runtime::pty::snapshot_from_vt_bytes;
        use iced::Color;

        assert_eq!(compute_terminal_grid_size(100.0, 40.0), (20, 5));
        let (cols, rows) = compute_terminal_grid_size(900.0, 380.0);
        assert!(cols > 100);
        assert!(rows > 20);

        let pack = ThemeChoice::DarkZeroChrome.theme_pack();
        assert_eq!(
            resolve_terminal_color(TerminalColor::Rgb(12, 34, 56), &pack),
            Color::from_rgb8(12, 34, 56)
        );
        assert_eq!(
            resolve_terminal_color(TerminalColor::Indexed(196), &pack),
            Color::from_rgb8(255, 0, 0)
        );
        assert_eq!(
            resolve_terminal_color(TerminalColor::Indexed(232), &pack),
            Color::from_rgb8(8, 8, 8)
        );

        let vt = b"\x1b[?1h\x1b[?1049h\x1b[31mRED \x1b[38;5;202mC256 \x1b[38;2;10;200;30mRGB \x1b[7mINV\x1b[0m";
        let snap = snapshot_from_vt_bytes("test-pty", 80, 24, vt);
        assert!(snap.app_cursor_mode);
        assert!(snap.alt_screen);
        assert!(!snap.styled_rows.is_empty());

        let spans = &snap.styled_rows[0].spans;
        assert!(
            spans
                .iter()
                .any(|s| s.fg == TerminalColor::Indexed(1) && s.text.contains("RED"))
        );
        assert!(
            spans
                .iter()
                .any(|s| s.fg == TerminalColor::Indexed(202) && s.text.contains("C256"))
        );
        assert!(
            spans
                .iter()
                .any(|s| s.fg == TerminalColor::Rgb(10, 200, 30) && s.text.contains("RGB"))
        );
        assert!(spans.iter().any(|s| s.inverse && s.text.contains("INV")));
    }

    #[test]
    fn command_palette_shows_zero_raw_ids_and_updates_dynamic_version_and_banners() {
        use crate::views::clean_chat::filtered_palette_entries;
        use arccode_core::APP_VERSION;

        assert_ne!(APP_VERSION, "0.1.0-mvp");
        assert!(APP_VERSION.starts_with("0.2"));

        let expected_mod = if cfg!(target_os = "macos") {
            "Cmd+"
        } else {
            "Ctrl+"
        };

        for lang in [Language::Es, Language::En] {
            let entries = filtered_palette_entries(lang, "");
            assert!(!entries.is_empty());
            for entry in &entries {
                assert!(
                    !entry.title.contains('.'),
                    "Palette title leaked raw command id: {} ({})",
                    entry.title,
                    entry.command_id
                );
                assert_ne!(entry.title, entry.command_id);
            }
            let palette_entry = entries
                .iter()
                .find(|e| e.command_id == "command.palette")
                .expect("palette command present");
            let sc = palette_entry.shortcut.as_deref().expect("palette shortcut");
            assert!(sc.contains(expected_mod), "expected {expected_mod} in {sc}");

            let filtered = filtered_palette_entries(lang, "Turbo");
            assert!(!filtered.is_empty());
            assert!(filtered.iter().any(|e| e.command_id == "mode.toggle_turbo"));

            assert!(!lang.t("banner.empty_state").contains("Engranaje"));
            assert!(!lang.t("banner.empty_state").contains("Gear"));
            assert!(!lang.t("banner.empty_state_ready").contains("API key"));
        }
    }
}
