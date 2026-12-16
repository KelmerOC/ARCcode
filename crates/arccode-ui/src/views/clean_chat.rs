//! Zero-Chrome Clean Chat view with lazy tabs (`TabState::Unbuilt`), Build/Plan pill,
//! Exact vs Estimated context meter, command palette, shortcuts guide, and settings drawer.

use arccode_core::commands::CommandRegistry;
use arccode_core::guard::{ContextAlert, ContextUsageSource};
use arccode_core::ui_utils::{TabState, ThemePackDef};
use iced::widget::{button, column, container, row, scrollable, text, text_input};
use iced::{Alignment, Border, Element, Length};

use crate::app::{ArcCodeApp, Message};
use crate::i18n::Language;
use crate::themes::rgb_to_color;
use crate::widgets::{approval_modal, chat_bar, output_viewer};

/// Renders the Clean Chat MVP view.
pub fn view<'a>(app: &'a ArcCodeApp, pack: &ThemePackDef) -> Element<'a, Message> {
    let lang = app.lang;
    let active_tab = app.active_tab();

    // 1. Minimal Zero-Chrome top strip: lazy tabs + Build/Plan pill + Safe mode + Palette + Help
    let mut tab_strip = row![].spacing(6).align_y(Alignment::Center);
    for (idx, tab) in app.tabs.iter().enumerate() {
        let label = if idx == app.active_tab_idx {
            format!("• {}", tab.title)
        } else if tab.state.is_built() {
            tab.title.clone()
        } else {
            format!("{} (lazy)", tab.title)
        };
        tab_strip = tab_strip.push(
            button(text(label).size(12))
                .padding([4, 10])
                .on_press(Message::SelectTab(idx)),
        );
    }
    tab_strip = tab_strip.push(
        button(text(lang.t("new_tab")).size(12))
            .padding([4, 10])
            .on_press(Message::NewTab),
    );

    let mode_label = if active_tab.work_mode.allows_write_tools() {
        lang.t("mode.build")
    } else {
        lang.t("mode.plan")
    };
    let mode_color = if active_tab.work_mode.allows_write_tools() {
        pack.ui.accent
    } else {
        pack.ui.warning
    };
    let mode_pill = button(text(mode_label).size(12).color(rgb_to_color(mode_color)))
        .padding([4, 10])
        .on_press(Message::ToggleBuildPlan);

    let top_bar = container(
        row![
            scrollable(tab_strip).direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::hidden(),
            )),
            row![
                mode_pill,
                container(
                    text(lang.t("safety.safe"))
                        .size(11)
                        .color(rgb_to_color(pack.ui.success)),
                )
                .padding([4, 8]),
                button(text(lang.t("palette.btn")).size(11))
                    .padding([4, 8])
                    .on_press(Message::TogglePalette),
                button(text(lang.t("help.btn")).size(11))
                    .padding([4, 8])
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
        if built.messages.is_empty() && built.streaming_text.is_empty() {
            main_col = main_col.push(
                container(
                    text(lang.t("banner.empty_state"))
                        .size(14)
                        .color(rgb_to_color(pack.ui.text_muted)),
                )
                .padding(16),
            );
        } else {
            for entry in &built.messages {
                let role_color = if entry.is_user {
                    pack.ui.accent
                } else {
                    pack.ui.success
                };
                main_col = main_col.push(
                    container(
                        column![
                            text(&entry.author).size(11).color(rgb_to_color(role_color)),
                            text(&entry.body)
                                .size(14)
                                .color(rgb_to_color(pack.ui.text_primary)),
                        ]
                        .spacing(4),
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
                    stream_col = stream_col.push(
                        text(&built.streaming_text)
                            .size(14)
                            .color(rgb_to_color(pack.ui.text_primary)),
                    );
                }
                main_col = main_col.push(container(stream_col).padding(10));
            }
        }
    }

    let conversation = scrollable(main_col).height(Length::Fill);

    // 3. Optional overlays (Settings Drawer, Command Palette, Shortcuts Guide)
    let mut body = column![top_bar, conversation]
        .spacing(8)
        .height(Length::Fill);

    if app.show_palette {
        body = body.push(view_palette(app, pack));
    }
    if app.show_help {
        body = body.push(view_help(lang, pack));
    }
    if app.show_settings {
        body = body.push(view_settings(app, pack));
    }

    if let Some(pending) = &app.pending_approval {
        body = body.push(approval_modal::view(pending, lang, pack));
    }

    if let TabState::Built(built) = &active_tab.state {
        if !built.ansi_lines.is_empty() {
            body = body.push(output_viewer::view(&built.ansi_lines, lang, pack));
        }

        // 4. Context meter + discreet model attribution footer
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
            .unwrap_or("Tier 1 · Offline Ready");
        let meta_row = row![
            ctx_line,
            text(format!("  |  {footer_model}"))
                .size(11)
                .color(rgb_to_color(pack.ui.text_muted)),
        ]
        .padding([0, 12]);
        body = body.push(meta_row);

        let chat_bar_elem = chat_bar::view(
            &built.editor,
            &app.combo_options,
            Some(&app.selected_combo),
            app.is_streaming,
            built.failover_banner.as_deref(),
            app.notice_banner.as_deref(),
            lang,
            pack,
        );
        body = body.push(container(chat_bar_elem).padding(iced::Padding {
            top: 0.0,
            right: 12.0,
            bottom: 12.0,
            left: 12.0,
        }));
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
    let reg = CommandRegistry::default_mvp();
    let mut col = column![
        row![
            text(app.lang.t("palette.title"))
                .size(13)
                .color(rgb_to_color(pack.ui.accent)),
            button(text(app.lang.t("settings.close")).size(11))
                .padding([2, 8])
                .on_press(Message::TogglePalette),
        ]
        .spacing(12)
    ]
    .spacing(6);

    for (idx, spec) in reg.list().iter().take(8).enumerate() {
        let marker = if idx == app.palette_nav.selected {
            ">"
        } else {
            " "
        };
        let id_str = spec.id.0.clone();
        col = col.push(
            button(
                text(format!("{marker} {}", spec.id.0))
                    .size(12)
                    .color(rgb_to_color(pack.ui.text_primary)),
            )
            .padding([4, 8])
            .on_press(Message::ExecutePaletteCommand(id_str)),
        );
    }

    container(container(col).padding(10).style({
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
    }))
    .padding([0, 12])
    .into()
}

fn view_help<'a>(lang: Language, pack: &ThemePackDef) -> Element<'a, Message> {
    let col = column![
        row![
            text(lang.t("help.title"))
                .size(13)
                .color(rgb_to_color(pack.ui.accent)),
            button(text(lang.t("settings.close")).size(11))
                .padding([2, 8])
                .on_press(Message::ToggleHelp),
        ]
        .spacing(12),
        text("Mod+Shift+B : Build <-> Plan  |  Mod+Shift+P : Paleta  |  Mod+Shift+Backspace : Parada de Emergencia")
            .size(12)
            .color(rgb_to_color(pack.ui.text_primary)),
        text("Mod+N : Nuevo hilo  |  F1 : Ayuda  |  Esc : Cerrar modal  |  Enter : Enviar (en editor)")
            .size(12)
            .color(rgb_to_color(pack.ui.text_muted)),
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
    let col = column![
        row![
            text(lang.t("settings.title"))
                .size(13)
                .color(rgb_to_color(pack.ui.accent)),
            button(text(lang.t("settings.close")).size(11))
                .padding([2, 8])
                .on_press(Message::ToggleSettings),
        ]
        .spacing(12),
        row![
            text(lang.t("settings.language")).size(12),
            button(text(lang.code()).size(12))
                .padding([4, 10])
                .on_press(Message::ToggleLanguage),
            text(lang.t("settings.theme")).size(12),
            button(text(app.theme_choice.label()).size(12))
                .padding([4, 10])
                .on_press(Message::CycleTheme),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        row![
            text_input(lang.t("settings.key_placeholder"), &app.settings_api_key)
                .secure(true)
                .on_input(Message::SettingsApiKeyChanged)
                .width(Length::Fill),
            button(text(lang.t("settings.save_key")).size(12))
                .padding([6, 12])
                .on_press(Message::SaveProviderKey),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(8);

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
