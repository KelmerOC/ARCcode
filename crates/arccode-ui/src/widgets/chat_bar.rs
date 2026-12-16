//! Clean chat bar with provider selector, live-filtered model selector,
//! discreet refresh control, contextual combo health warnings, and settings gear.

use arccode_core::model_discovery::ComboSubstitutionWarning;
use arccode_core::ui_utils::ThemePackDef;
use iced::widget::{button, column, container, pick_list, row, text, text_editor};
use iced::{Alignment, Border, Element, Length};

use crate::app::{Message, ModelOption, ProviderChoice};
use crate::i18n::Language;
use crate::themes::{btn_danger, btn_primary, btn_secondary, rgb_to_color};

/// Renders the clean chat bottom bar (`Input`, `Mic lazy`, `Provider + Model + ↻`, `Send/Stop` + `Gear`).
#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    content: &'a text_editor::Content,
    selected_provider: ProviderChoice,
    model_options: &'a [ModelOption],
    selected_model: Option<ModelOption>,
    is_refreshing: bool,
    combo_warnings: &'a [ComboSubstitutionWarning],
    is_streaming: bool,
    failover_banner: Option<&'a str>,
    notice_banner: Option<&'a str>,
    lang: Language,
    pack: &ThemePackDef,
) -> Element<'a, Message> {
    let mut stack = column![].spacing(6);

    if let Some(first_warn) = combo_warnings.first() {
        let warn_text = format!(
            "{} -> Sugerido: {}",
            first_warn.reason, first_warn.suggested_model_id
        );
        stack = stack.push(
            container(
                row![
                    text(warn_text)
                        .size(12)
                        .color(rgb_to_color(pack.ui.warning))
                        .width(Length::Fill),
                    button(text(lang.t("combo.apply_sub")).size(11))
                        .padding([4, 10])
                        .style(btn_secondary(pack))
                        .on_press(Message::ApplyComboSubstitutions),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([4, 8]),
        );
    }

    if let Some(failover) = failover_banner {
        stack = stack.push(
            container(
                text(format!("{}: {failover}", lang.t("banner.failover")))
                    .size(12)
                    .color(rgb_to_color(pack.ui.warning)),
            )
            .padding([4, 8]),
        );
    }

    if let Some(notice) = notice_banner {
        stack = stack.push(
            container(
                text(notice)
                    .size(12)
                    .color(rgb_to_color(pack.ui.text_muted)),
            )
            .padding([2, 8]),
        );
    }

    let editor = text_editor(content)
        .placeholder(lang.t("chat.placeholder"))
        .height(Length::Fixed(72.0))
        .on_action(Message::EditorAction);

    let mic_btn = button(text(lang.t("chat.mic_lazy")).size(12))
        .padding([6, 10])
        .width(Length::Shrink)
        .style(btn_secondary(pack))
        .on_press(Message::VoiceStubClicked);

    let provider_picker = pick_list(
        &ProviderChoice::ALL_BAR[..],
        Some(selected_provider),
        Message::SelectProvider,
    )
    .width(Length::Shrink)
    .text_size(12)
    .padding([6, 10]);

    let mut controls = row![mic_btn, provider_picker]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    if selected_provider != ProviderChoice::AutoCombo {
        let status_badge = selected_model.as_ref().and_then(|opt| {
            if opt.label.contains("· ✕ ") {
                Some(("✕", pack.ui.danger))
            } else if opt.label.contains("· ✓ ") {
                Some(("✓", pack.ui.success))
            } else {
                None
            }
        });
        let model_picker = container(
            pick_list(model_options, selected_model, Message::SelectModel)
                .placeholder("Sin modelos filtrados")
                .width(Length::Fill)
                .text_size(12)
                .padding([6, 10]),
        )
        .width(Length::Fill)
        .clip(true);
        controls = controls.push(model_picker);
        if let Some((glyph, glyph_color)) = status_badge {
            controls = controls.push(
                text(glyph)
                    .size(13)
                    .width(Length::Shrink)
                    .color(rgb_to_color(glyph_color)),
            );
        }
    }

    let refresh_target = if selected_provider == ProviderChoice::AutoCombo {
        String::from("all")
    } else {
        selected_provider.provider_id().to_string()
    };
    let refresh_label = if is_refreshing { "..." } else { "↻" };
    let refresh_btn = button(text(refresh_label).size(12))
        .padding([6, 10])
        .width(Length::Shrink)
        .style(btn_secondary(pack))
        .on_press(Message::RefreshModels {
            provider_id: refresh_target,
            force: true,
        });
    controls = controls.push(refresh_btn);

    let send_or_stop = if is_streaming {
        button(text(lang.t("chat.stop")).size(12))
            .padding([6, 14])
            .width(Length::Shrink)
            .style(btn_danger(pack))
            .on_press(Message::EmergencyStop)
    } else {
        button(text(lang.t("chat.send")).size(12))
            .padding([6, 14])
            .width(Length::Shrink)
            .style(btn_primary(pack))
            .on_press(Message::SendPrompt)
    };

    let gear_btn = button(text(lang.t("chat.gear")).size(12))
        .padding([6, 10])
        .width(Length::Shrink)
        .style(btn_secondary(pack))
        .on_press(Message::ToggleSettings);

    controls = controls.push(send_or_stop).push(gear_btn);

    let bar = container(column![editor, controls].spacing(8))
        .padding(10)
        .width(Length::Fill)
        .style({
            let surface = rgb_to_color(pack.ui.surface);
            let border = rgb_to_color(pack.ui.border);
            move |_theme| container::Style {
                background: Some(surface.into()),
                border: Border {
                    color: border,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..Default::default()
            }
        });

    stack.push(bar).into()
}
