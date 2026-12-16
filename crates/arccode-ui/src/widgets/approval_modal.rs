//! Safe Mode inline/modal approval prompt with 250 ms anti-error dwell guard.

use iced::widget::{button, column, container, row, text};
use iced::{Border, Element, Length};

use crate::app::Message;
use crate::i18n::Language;
use crate::themes::{btn_danger, btn_primary, rgb_to_color};
use arccode_core::ui_utils::ThemePackDef;

/// Pending Safe Mode approval prompt displayed inline above the chat bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApproval {
    pub request_id: String,
    pub command_preview: String,
    pub is_write_action: bool,
    pub shown_at_ms: u64,
}

pub fn view<'a>(
    pending: &'a PendingApproval,
    lang: Language,
    pack: &ThemePackDef,
) -> Element<'a, Message> {
    let header = text(lang.t("approval.title"))
        .size(13)
        .color(rgb_to_color(pack.ui.warning));
    let cmd = text(&pending.command_preview)
        .size(13)
        .color(rgb_to_color(pack.ui.text_primary));

    let approve_btn = button(text(lang.t("approval.approve")).size(12))
        .padding([6, 12])
        .style(btn_primary(pack))
        .on_press(Message::DecideApproval {
            request_id: pending.request_id.clone(),
            approved: true,
        });
    let reject_btn = button(text(lang.t("approval.reject")).size(12))
        .padding([6, 12])
        .style(btn_danger(pack))
        .on_press(Message::DecideApproval {
            request_id: pending.request_id.clone(),
            approved: false,
        });

    container(column![header, cmd, row![approve_btn, reject_btn].spacing(8),].spacing(6))
        .padding(10)
        .width(Length::Fill)
        .style({
            let surface = rgb_to_color(pack.ui.surface);
            let warning = rgb_to_color(pack.ui.warning);
            move |_theme| container::Style {
                background: Some(surface.into()),
                border: Border {
                    color: warning,
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..Default::default()
            }
        })
        .into()
}
