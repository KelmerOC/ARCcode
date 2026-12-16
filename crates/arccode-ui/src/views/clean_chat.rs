//! Zero-Chrome Clean Chat view with lazy tabs (`TabState::Unbuilt`), WCAG AA Build/Plan pills,
//! Thinking & Error cards, native Markdown rendering, real OS shortcuts, and clean Settings drawer.

use std::time::{SystemTime, UNIX_EPOCH};

use arccode_core::commands::{CommandRegistry, ExecutionMode};
use arccode_core::guard::{ContextAlert, ContextUsageSource};
use arccode_core::model_discovery::PROVIDER_OLLAMA;
use arccode_core::ui_utils::{TabState, ThemePackDef};
use iced::widget::{Id, button, column, container, pick_list, row, scrollable, text, text_input};
use iced::{Alignment, Border, Element, Length};

use crate::app::{ArcCodeApp, Message, ProviderChoice};
use crate::i18n::{Language, format_command_shortcut, mod_key_name};
use crate::themes::{
    btn_mode_build, btn_mode_plan, btn_secondary, btn_tab, btn_toggle, rgb_to_color,
};
use crate::widgets::{
    approval_modal, chat_bar, diff_viewer, markdown_view, output_viewer, terminal,
};

/// Widget ID for the Command Palette search input so opening it focuses immediately.
pub const PALETTE_SEARCH_INPUT_ID: &str = "arccode_palette_search";

/// Localized, human-readable Command Palette item with OS-specific shortcut label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    pub command_id: String,
    pub title: String,
    pub shortcut: Option<String>,
}

/// Builds the localized, query-filtered list of Command Palette entries without raw command IDs.
pub fn filtered_palette_entries(lang: Language, query: &str) -> Vec<PaletteEntry> {
    let reg = CommandRegistry::default_mvp();
    let q = query.trim().to_ascii_lowercase();
    reg.list()
        .iter()
        .filter_map(|spec| {
            let title = lang.command_title(&spec.id.0).to_string();
            let shortcut = format_command_shortcut(&spec.id.0);
            if !q.is_empty() {
                let title_match = title.to_ascii_lowercase().contains(&q);
                let shortcut_match = shortcut
                    .as_deref()
                    .is_some_and(|s| s.to_ascii_lowercase().contains(&q));
                if !title_match && !shortcut_match {
                    return None;
                }
            }
            Some(PaletteEntry {
                command_id: spec.id.0.clone(),
                title,
                shortcut,
            })
        })
        .collect()
}

/// Renders the Clean Chat MVP view.
pub fn view<'a>(app: &'a ArcCodeApp, pack: &ThemePackDef) -> Element<'a, Message> {
    let lang = app.lang;
    let active_tab = app.active_tab();

    // 1. Minimal Zero-Chrome top strip: lazy tabs + Build/Plan pill + Safe mode + Palette + Help
    let mut tab_strip = row![].spacing(6).align_y(Alignment::Center);
    for (idx, tab) in app.tabs.iter().enumerate() {
        let is_active = idx == app.active_tab_idx;
        let label = if is_active {
            format!("• {}", tab.title)
        } else if tab.state.is_built() {
            tab.title.clone()
        } else {
            format!("{} (lazy)", tab.title)
        };
        tab_strip = tab_strip.push(
            button(text(label).size(12))
                .padding([4, 10])
                .style(btn_tab(pack, is_active))
                .on_press(Message::SelectTab(idx)),
        );
    }
    tab_strip = tab_strip.push(
        button(text(lang.t("new_tab")).size(12))
            .padding([4, 10])
            .style(btn_secondary(pack))
            .on_press(Message::NewTab),
    );

    let mode_pill = if active_tab.work_mode.allows_write_tools() {
        let tokens = pack.mode_build_tokens();
        button(
            text(lang.t("mode.build"))
                .size(12)
                .color(rgb_to_color(tokens.text)),
        )
        .padding([4, 10])
        .style(btn_mode_build(pack))
        .on_press(Message::ToggleBuildPlan)
    } else {
        let tokens = pack.mode_plan_tokens();
        button(
            text(lang.t("mode.plan"))
                .size(12)
                .color(rgb_to_color(tokens.text)),
        )
        .padding([4, 10])
        .style(btn_mode_plan(pack))
        .on_press(Message::ToggleBuildPlan)
    };

    let top_bar = container(
        row![
            scrollable(tab_strip).direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::hidden(),
            )),
            row![
                mode_pill,
                button(
                    text(if app.execution_mode == ExecutionMode::Turbo {
                        lang.t("safety.turbo")
                    } else {
                        lang.t("safety.safe")
                    })
                    .size(11)
                    .color(rgb_to_color(
                        if app.execution_mode == ExecutionMode::Turbo {
                            pack.ui.warning
                        } else {
                            pack.ui.success
                        }
                    ))
                )
                .padding([4, 8])
                .style(btn_toggle(pack, app.execution_mode == ExecutionMode::Turbo))
                .on_press(Message::ToggleTurboMode),
                button(text(lang.t("pty.btn")).size(11))
                    .padding([4, 8])
                    .style(btn_toggle(pack, app.show_terminal))
                    .on_press(Message::ToggleTerminal),
                button(text(lang.t("diffs.btn")).size(11))
                    .padding([4, 8])
                    .style(btn_toggle(pack, app.show_diffs))
                    .on_press(Message::ToggleDiffs),
                button(text(lang.t("palette.btn")).size(11))
                    .padding([4, 8])
                    .style(btn_secondary(pack))
                    .on_press(Message::TogglePalette),
                button(text(lang.t("help.btn")).size(11))
                    .padding([4, 8])
                    .style(btn_secondary(pack))
                    .on_press(Message::ToggleHelp),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding([8, 12])
    .width(Length::Fill)
    .height(Length::Shrink)
    .style({
        let surface = rgb_to_color(pack.ui.surface);
        let border = rgb_to_color(pack.ui.border);
        move |_t| container::Style {
            background: Some(surface.into()),
            border: Border {
                color: border,
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        }
    });

    // 2. Main conversation area
    let mut main_col = column![].spacing(10).padding(16).width(Length::Fill);
    if let TabState::Built(built) = &active_tab.state {
        if built.messages.is_empty()
            && !built.is_thinking
            && built.streaming_text.is_empty()
            && built.streaming_reasoning.is_empty()
        {
            let empty_key = if app.configured_providers.is_empty() {
                "banner.empty_state"
            } else {
                "banner.empty_state_ready"
            };
            main_col = main_col.push(
                container(
                    text(lang.t(empty_key))
                        .size(14)
                        .color(rgb_to_color(pack.ui.text_muted)),
                )
                .padding(16),
            );
        } else {
            for entry in &built.messages {
                let (author_color, border_color) = if entry.is_error {
                    (pack.ui.danger, pack.ui.danger)
                } else if entry.is_user {
                    (pack.ui.accent, pack.ui.border)
                } else {
                    (pack.ui.success, pack.ui.border)
                };

                let body_elem: Element<'_, Message> = if entry.is_user {
                    text(&entry.body)
                        .size(14)
                        .color(rgb_to_color(pack.ui.text_primary))
                        .into()
                } else if entry.is_error {
                    text(&entry.body)
                        .size(14)
                        .color(rgb_to_color(pack.ui.danger))
                        .into()
                } else {
                    markdown_view::view_markdown(&entry.body, pack)
                };

                main_col = main_col.push(
                    container(
                        column![
                            text(&entry.author)
                                .size(11)
                                .color(rgb_to_color(author_color)),
                            body_elem,
                        ]
                        .spacing(6),
                    )
                    .padding(12)
                    .width(Length::Fill)
                    .style({
                        let surface = rgb_to_color(pack.ui.surface);
                        let border = rgb_to_color(border_color);
                        move |_t| container::Style {
                            background: Some(surface.into()),
                            border: Border {
                                color: border,
                                width: 1.0,
                                radius: 6.0.into(),
                            },
                            ..Default::default()
                        }
                    }),
                );
            }

            if built.is_thinking
                && built.streaming_reasoning.is_empty()
                && built.streaming_text.is_empty()
            {
                main_col = main_col.push(
                    container(
                        text(lang.t("chat.thinking"))
                            .size(13)
                            .color(rgb_to_color(pack.ui.text_muted)),
                    )
                    .padding(10)
                    .width(Length::Fill)
                    .style({
                        let surface = rgb_to_color(pack.ui.surface);
                        let border = rgb_to_color(pack.ui.border);
                        move |_t| container::Style {
                            background: Some(surface.into()),
                            border: Border {
                                color: border,
                                width: 1.0,
                                radius: 6.0.into(),
                            },
                            ..Default::default()
                        }
                    }),
                );
            }

            if !built.streaming_reasoning.is_empty() || !built.streaming_text.is_empty() {
                let mut stream_col = column![].spacing(4);
                if !built.streaming_reasoning.is_empty() {
                    stream_col = stream_col.push(
                        text(&built.streaming_reasoning)
                            .size(12)
                            .color(rgb_to_color(pack.ui.text_muted)),
                    );
                }
                if !built.streaming_text.is_empty() {
                    stream_col =
                        stream_col.push(markdown_view::view_markdown(&built.streaming_text, pack));
                }
                main_col = main_col.push(container(stream_col).padding(10));
            }
        }
    }

    let has_large_panel =
        app.show_palette || app.show_settings || app.show_diffs || app.show_terminal;
    let conversation = scrollable(main_col).height(if has_large_panel {
        Length::FillPortion(2)
    } else {
        Length::Fill
    });

    // 3. Center band distributed with FillPortion + clipping so bottom bar is ALWAYS visible
    let mut center_col = column![conversation]
        .spacing(8)
        .width(Length::Fill)
        .height(Length::Fill);

    if app.show_palette {
        center_col = center_col.push(
            container(view_palette(app, pack))
                .width(Length::Fill)
                .height(Length::FillPortion(3))
                .clip(true),
        );
    }
    if app.show_help {
        center_col = center_col.push(view_help(lang, pack));
    }
    if app.show_settings {
        center_col = center_col.push(
            container(scrollable(view_settings(app, pack)).height(Length::Fill))
                .width(Length::Fill)
                .height(Length::FillPortion(3))
                .clip(true),
        );
    }

    if app.emergency_recovery_visible {
        center_col = center_col.push(view_emergency_recovery(app, pack));
    }

    if app.show_diffs {
        center_col = center_col.push(
            container(diff_viewer::view(
                &app.diff_agent_id,
                &app.diff_entries,
                app.selected_diff_file.as_deref(),
                &app.active_diff_hunks,
                lang,
                pack,
            ))
            .width(Length::Fill)
            .height(Length::FillPortion(2))
            .clip(true),
        );
    }

    if app.show_terminal {
        center_col = center_col.push(
            container(terminal::view(
                app.terminal_snapshot.as_ref(),
                app.terminal_focused,
                app.ime_preedit.as_deref(),
                app.terminal_session,
                lang,
                pack,
            ))
            .width(Length::Fill)
            .height(Length::FillPortion(3))
            .clip(true),
        );
    }

    if let Some(pending) = &app.pending_approval {
        center_col = center_col.push(approval_modal::view(pending, lang, pack));
    }

    if let TabState::Built(built) = &active_tab.state
        && !built.ansi_lines.is_empty()
    {
        center_col = center_col.push(output_viewer::view(&built.ansi_lines, lang, pack));
    }

    let center_region = container(center_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true);

    let mut body = column![top_bar, center_region]
        .spacing(8)
        .width(Length::Fill)
        .height(Length::Fill);

    if let TabState::Built(built) = &active_tab.state {
        // 4. Fixed bottom dock (Shrink): Context meter + chat input & controls always 100% visible
        let ctx_line = match &built.context_meter {
            Some(meter) => {
                let src_label = match meter.source {
                    ContextUsageSource::Exact => lang.t("ctx.exact"),
                    ContextUsageSource::Estimated => lang.t("ctx.estimated"),
                    ContextUsageSource::CliManaged => lang.t("ctx.cli"),
                };
                let alert_color = match meter.alert() {
                    ContextAlert::Normal => pack.ui.text_muted,
                    ContextAlert::Warning75 => pack.ui.warning,
                    ContextAlert::Critical90 => pack.ui.danger,
                };
                let prov = if meter.provisional {
                    " · provisional"
                } else {
                    ""
                };
                text(format!(
                    "{src_label}{prov}: {} / {} tok ({:.0}%)",
                    meter.used_tokens,
                    meter.max_tokens,
                    meter.ratio() * 100.0
                ))
                .size(11)
                .color(rgb_to_color(alert_color))
            }
            None => text(format!("{}: 0 tok", lang.t("ctx.estimated")))
                .size(11)
                .color(rgb_to_color(pack.ui.text_muted)),
        };

        let footer_model = built
            .last_model_footer
            .as_deref()
            .unwrap_or("Tier 1 · Descubrimiento real");
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let catalog_status = app.catalog_status_text(app.selected_provider.provider_id(), now_ms);
        let meta_row = row![
            ctx_line,
            text(format!("  |  {footer_model}  |  {catalog_status}"))
                .size(11)
                .color(rgb_to_color(pack.ui.text_muted)),
        ]
        .padding([0, 12]);

        let is_refreshing = if app.selected_provider == ProviderChoice::AutoCombo {
            !app.refreshing_providers.is_empty()
        } else {
            app.refreshing_providers
                .contains(app.selected_provider.provider_id())
        };
        let chat_bar_elem = chat_bar::view(
            &built.editor,
            app.selected_provider,
            &app.model_options,
            app.selected_model_option(),
            is_refreshing,
            &app.combo_warnings,
            app.is_streaming,
            built.failover_banner.as_deref(),
            app.notice_banner.as_deref(),
            lang,
            pack,
        );
        let bottom_dock = column![
            meta_row,
            container(chat_bar_elem).padding(iced::Padding {
                top: 0.0,
                right: 12.0,
                bottom: 12.0,
                left: 12.0,
            }),
        ]
        .spacing(4)
        .width(Length::Fill)
        .height(Length::Shrink);
        body = body.push(bottom_dock);
    }

    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style({
            let bg = rgb_to_color(pack.ui.background);
            move |_t| container::Style {
                background: Some(bg.into()),
                ..Default::default()
            }
        })
        .into()
}

fn view_palette<'a>(app: &'a ArcCodeApp, pack: &ThemePackDef) -> Element<'a, Message> {
    let lang = app.lang;
    let entries = filtered_palette_entries(lang, &app.palette_query);
    let selected_idx = if entries.is_empty() {
        0
    } else {
        app.palette_nav.selected.min(entries.len() - 1)
    };

    let header = row![
        text(lang.t("palette.title"))
            .size(13)
            .color(rgb_to_color(pack.ui.accent))
            .width(Length::Fill),
        button(text(lang.t("settings.close")).size(11))
            .padding([2, 8])
            .style(btn_secondary(pack))
            .on_press(Message::TogglePalette),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let search_box = text_input(lang.t("palette.search_placeholder"), &app.palette_query)
        .id(Id::new(PALETTE_SEARCH_INPUT_ID))
        .on_input(Message::PaletteQueryChanged)
        .on_submit(Message::PaletteSubmit)
        .size(13)
        .padding([6, 10])
        .width(Length::Fill);

    let mut list_col = column![].spacing(4).width(Length::Fill);
    if entries.is_empty() {
        list_col = list_col.push(
            text(lang.t("palette.empty"))
                .size(12)
                .color(rgb_to_color(pack.ui.text_muted)),
        );
    } else {
        for (idx, entry) in entries.into_iter().enumerate() {
            let is_selected = idx == selected_idx;
            let marker = if is_selected { "▸" } else { " " };
            let shortcut_txt = entry.shortcut.unwrap_or_default();
            let row_content = row![
                text(format!("{marker} {}", entry.title))
                    .size(12)
                    .color(rgb_to_color(pack.ui.text_primary))
                    .width(Length::Fill),
                text(shortcut_txt)
                    .size(11)
                    .color(rgb_to_color(pack.ui.text_muted))
                    .width(Length::Shrink),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .width(Length::Fill);

            list_col = list_col.push(
                button(row_content)
                    .padding([5, 10])
                    .width(Length::Fill)
                    .style(btn_toggle(pack, is_selected))
                    .on_press(Message::ExecutePaletteCommand(entry.command_id)),
            );
        }
    }

    let col = column![
        header,
        search_box,
        scrollable(list_col).height(Length::Fill),
    ]
    .spacing(8)
    .width(Length::Fill)
    .height(Length::Fill);

    container(
        container(col)
            .padding(10)
            .width(Length::Fill)
            .height(Length::Fill)
            .style({
                let surface = rgb_to_color(pack.ui.surface);
                let border = rgb_to_color(pack.ui.accent);
                move |_t| container::Style {
                    background: Some(surface.into()),
                    border: Border {
                        color: border,
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..Default::default()
                }
            }),
    )
    .padding([0, 12])
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// Formats localized shortcut help lines using the host OS modifier (`Ctrl` or `Cmd`).
pub fn help_shortcut_lines() -> (String, String) {
    let m = mod_key_name();
    (
        format!(
            "{m}+Shift+B : Build <-> Plan  |  {m}+Shift+P : Paleta  |  {m}+Shift+Backspace : Parada de Emergencia"
        ),
        format!(
            "{m}+N : Nuevo hilo  |  {m}+Shift+M : Voz  |  F1 : Ayuda  |  Esc : Cerrar modal  |  Enter : Enviar"
        ),
    )
}

fn view_help<'a>(lang: Language, pack: &ThemePackDef) -> Element<'a, Message> {
    let (line1, line2) = help_shortcut_lines();
    let col = column![
        row![
            text(lang.t("help.title"))
                .size(13)
                .color(rgb_to_color(pack.ui.accent)),
            button(text(lang.t("settings.close")).size(11))
                .padding([2, 8])
                .style(btn_secondary(pack))
                .on_press(Message::ToggleHelp),
        ]
        .spacing(12),
        text(line1)
            .size(12)
            .color(rgb_to_color(pack.ui.text_primary)),
        text(line2).size(12).color(rgb_to_color(pack.ui.text_muted)),
    ]
    .spacing(6);

    container(container(col).padding(10).style({
        let surface = rgb_to_color(pack.ui.surface);
        let border = rgb_to_color(pack.ui.border);
        move |_t| container::Style {
            background: Some(surface.into()),
            border: Border {
                color: border,
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        }
    }))
    .padding([0, 12])
    .into()
}

fn view_settings<'a>(app: &'a ArcCodeApp, pack: &ThemePackDef) -> Element<'a, Message> {
    let lang = app.lang;
    let settings_pid = app.settings_provider.provider_id();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let catalog_status = app.catalog_status_text(settings_pid, now_ms);
    let is_configured = app.is_provider_configured(settings_pid);
    let config_badge = if is_configured { "✓" } else { "○" };

    let free_label = format!(
        "[{}] {}",
        if app.filter_free_only { "✓" } else { " " },
        lang.t("settings.filter_free_only")
    );
    let non_chat_label = format!(
        "[{}] {}",
        if app.filter_show_non_chat { "✓" } else { " " },
        lang.t("settings.filter_show_all")
    );
    let refresh_label = if app.refreshing_providers.contains(settings_pid) {
        lang.t("settings.refreshing")
    } else {
        lang.t("settings.refresh_models")
    };

    let verify_label = if let Some((checked, total)) = app.verifying_status.get(settings_pid) {
        if *total > 0 {
            format!("{} ({checked}/{total})", lang.t("settings.verifying_free"))
        } else {
            String::from(lang.t("settings.verifying_free"))
        }
    } else {
        String::from(lang.t("settings.verify_free"))
    };

    let credential_row = if settings_pid == PROVIDER_OLLAMA {
        row![
            text(lang.t("settings.ollama_url"))
                .size(12)
                .width(Length::Shrink),
            text_input("http://127.0.0.1:11434", &app.ollama_base_url)
                .on_input(Message::OllamaBaseUrlChanged)
                .width(Length::Fill),
            button(text(lang.t("settings.save_ollama")).size(12))
                .padding([6, 12])
                .width(Length::Shrink)
                .style(btn_secondary(pack))
                .on_press(Message::SaveOllamaBaseUrl),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill)
    } else {
        row![
            text_input(lang.t("settings.key_placeholder"), &app.settings_api_key)
                .secure(true)
                .on_input(Message::SettingsApiKeyChanged)
                .width(Length::Fill),
            button(text(lang.t("settings.save_key")).size(12))
                .padding([6, 12])
                .width(Length::Shrink)
                .style(btn_secondary(pack))
                .on_press(Message::SaveProviderKey),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill)
    };

    let action_row = row![
        button(text(refresh_label).size(11))
            .padding([4, 10])
            .width(Length::Shrink)
            .style(btn_secondary(pack))
            .on_press(Message::RefreshModels {
                provider_id: settings_pid.to_string(),
                force: true,
            }),
        button(text(verify_label).size(11))
            .padding([4, 10])
            .width(Length::Shrink)
            .style(btn_secondary(pack))
            .on_press(Message::VerifyFreeModels {
                provider_id: settings_pid.to_string(),
            }),
        text(catalog_status)
            .size(11)
            .color(rgb_to_color(pack.ui.text_muted))
            .width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let col = column![
        row![
            text(lang.t("settings.title"))
                .size(13)
                .color(rgb_to_color(pack.ui.accent))
                .width(Length::Fill),
            button(text(lang.t("settings.close")).size(11))
                .padding([2, 8])
                .width(Length::Shrink)
                .style(btn_secondary(pack))
                .on_press(Message::ToggleSettings),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill),
        row![
            text(lang.t("settings.language")).size(12),
            button(text(lang.code()).size(12))
                .padding([4, 10])
                .width(Length::Shrink)
                .style(btn_secondary(pack))
                .on_press(Message::ToggleLanguage),
            text(lang.t("settings.theme")).size(12),
            button(text(app.theme_choice.label()).size(12))
                .padding([4, 10])
                .width(Length::Shrink)
                .style(btn_secondary(pack))
                .on_press(Message::CycleTheme),
            text(lang.t("settings.provider")).size(12),
            pick_list(
                &ProviderChoice::ALL_SETTINGS[..],
                Some(app.settings_provider),
                Message::SelectSettingsProvider,
            )
            .text_size(12)
            .padding([4, 10]),
            text(config_badge)
                .size(12)
                .color(rgb_to_color(if is_configured {
                    pack.ui.success
                } else {
                    pack.ui.text_muted
                })),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill),
        credential_row,
        row![
            button(text(free_label).size(11))
                .padding([4, 10])
                .width(Length::Shrink)
                .style(btn_toggle(pack, app.filter_free_only))
                .on_press(Message::ToggleFreeOnlyFilter),
            button(text(non_chat_label).size(11))
                .padding([4, 10])
                .width(Length::Shrink)
                .style(btn_toggle(pack, app.filter_show_non_chat))
                .on_press(Message::ToggleShowNonChatFilter),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill),
        action_row,
        view_pilot_cli_honesty_section(app, pack),
    ]
    .spacing(8)
    .width(Length::Fill);

    container(container(col).padding(10).width(Length::Fill).style({
        let surface = rgb_to_color(pack.ui.surface);
        let border = rgb_to_color(pack.ui.border);
        move |_t| container::Style {
            background: Some(surface.into()),
            border: Border {
                color: border,
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        }
    }))
    .width(Length::Fill)
    .padding([0, 12])
    .into()
}

fn view_emergency_recovery<'a>(app: &'a ArcCodeApp, pack: &ThemePackDef) -> Element<'a, Message> {
    let lang = app.lang;
    let cp_note = app
        .last_checkpoint_id
        .as_deref()
        .map(|id| format!(" · Checkpoint: {id}"))
        .unwrap_or_default();

    let bar = row![
        text(format!(
            "Parada de Emergencia activa (borradores intactos{cp_note})"
        ))
        .size(12)
        .color(rgb_to_color(pack.ui.warning))
        .width(Length::Fill),
        button(text(lang.t("estop.inspect")).size(11))
            .padding([4, 10])
            .style(btn_secondary(pack))
            .on_press(Message::ToggleDiffs),
        button(text(lang.t("estop.revert")).size(11))
            .padding([4, 10])
            .style(btn_secondary(pack))
            .on_press(Message::UndoTurn),
        button(text(lang.t("settings.close")).size(11))
            .padding([4, 8])
            .style(btn_secondary(pack))
            .on_press(Message::DismissEmergencyRecovery),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    container(container(bar).padding(8).width(Length::Fill).style({
        let surface = rgb_to_color(pack.ui.surface);
        let border = rgb_to_color(pack.ui.warning);
        move |_t| container::Style {
            background: Some(surface.into()),
            border: Border {
                color: border,
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        }
    }))
    .padding([0, 12])
    .into()
}

fn view_pilot_cli_honesty_section<'a>(
    app: &'a ArcCodeApp,
    pack: &ThemePackDef,
) -> Element<'a, Message> {
    let mut col = column![
        text("CLIs Piloto Aislados (Matriz de Honestidad — Fase 2a)")
            .size(12)
            .color(rgb_to_color(pack.ui.accent)),
    ]
    .spacing(4);

    if app.cli_adapters.is_empty() {
        col = col.push(
            text("claude / opencode: esperando detección en PATH (Proxy axum + Worktree listos).")
                .size(11)
                .color(rgb_to_color(pack.ui.text_muted)),
        );
    } else {
        for adapter in &app.cli_adapters {
            let status_txt = if adapter.available {
                "Instalado"
            } else {
                "No en PATH"
            };
            let mid_turn = if adapter.honesty.mid_turn_failover_supported {
                "Sí"
            } else {
                "No (entre turnos)"
            };
            let cli_id = adapter.cli_id.clone();
            col = col.push(
                row![
                    column![
                        text(format!(
                            "{} [{status_txt}] · {} · Relevo mid-turn: {mid_turn}",
                            adapter.honesty.managed_by_cli_label,
                            adapter.honesty.context_metering_label
                        ))
                        .size(11)
                        .color(rgb_to_color(pack.ui.text_primary)),
                        text(&adapter.honesty.auth_isolation_note)
                            .size(10)
                            .color(rgb_to_color(pack.ui.text_muted)),
                    ]
                    .width(Length::Fill),
                    button(text("Lanzar en PTY").size(11))
                        .padding([3, 10])
                        .style(btn_secondary(pack))
                        .on_press(Message::LaunchPilotCli(cli_id)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
    }

    container(col)
        .padding(8)
        .width(Length::Fill)
        .style({
            let bg = rgb_to_color(pack.ui.background);
            let border = rgb_to_color(pack.ui.border);
            move |_t| container::Style {
                background: Some(bg.into()),
                border: Border {
                    color: border,
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..Default::default()
            }
        })
        .into()
}
