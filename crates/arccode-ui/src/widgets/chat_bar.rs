//! Strict <=4 fixed-control chat bar with contextual banners and settings gear.

use iced::widget::{button, column, container, pick_list, row, text, text_editor};
use iced::{Alignment, Border, Element, Length};

use crate::app::Message;
use crate::i18n::Language;
use crate::themes::rgb_to_color;
use arccode_core::ui_utils::ThemePackDef;

/// Renders the clean chat bottom bar (`Input`, `Mic lazy`, `Model/Combo`, `Send/Stop` + `Gear`).
#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    content: &'a text_editor::Content,
    combo_options: &'a [String],
    selected_combo: Option<&'a String>,
    is_streaming: bool,
    failover_banner: Option<&'a str>,
    notice_banner: Option<&'a str>,
    lang: Language,
    pack: &ThemePackDef,
) -> Element<'a, Message> {
    let mut stack = column![].spacing(6);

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

    // 4 fixed visible controls (+ Gear button reserved for settings)
    let mic_btn = button(text(lang.t("chat.mic_lazy")).size(12))
        .padding([6, 10])
        .on_press(Message::VoiceStubClicked);

    let model_picker = pick_list(combo_options, selected_combo.cloned(), Message::SelectCombo)
        .text_size(12)
        .padding([6, 10]);

    let send_or_stop = if is_streaming {
        button(text(lang.t("chat.stop")).size(12))
            .padding([6, 14])
            .on_press(Message::EmergencyStop)
    } else {
        button(text(lang.t("chat.send")).size(12))
            .padding([6, 14])
            .on_press(Message::SendPrompt)
    };

    let gear_btn = button(text(lang.t("chat.gear")).size(12))
        .padding([6, 10])
        .on_press(Message::ToggleSettings);

    let controls = row![mic_btn, model_picker, send_or_stop, gear_btn,]
        .spacing(8)
        .align_y(Alignment::Center);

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
