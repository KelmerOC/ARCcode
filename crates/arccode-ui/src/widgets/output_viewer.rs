//! Lightweight Safe Mode ANSI output viewer (prior to Phase 2a interactive PTY).

use arccode_core::context_trim::strip_ansi_and_progress;
use arccode_core::ui_utils::ThemePackDef;
use iced::widget::{column, container, scrollable, text};
use iced::{Border, Element, Length};

use crate::app::Message;
use crate::i18n::Language;
use crate::themes::rgb_to_color;

pub fn view<'a>(lines: &'a [String], lang: Language, pack: &ThemePackDef) -> Element<'a, Message> {
    let mut list = column![
        text(lang.t("output.title"))
            .size(12)
            .color(rgb_to_color(pack.ui.text_muted))
    ]
    .spacing(4);

    for line in lines.iter().rev().take(60).rev() {
        let clean = strip_ansi_and_progress(line);
        list = list.push(
            text(clean)
                .size(12)
                .color(rgb_to_color(pack.ui.text_primary)),
        );
    }

    container(scrollable(list).height(Length::Fixed(130.0)))
        .padding(8)
        .width(Length::Fill)
        .style({
            let surface = rgb_to_color(pack.ui.surface);
            let border = rgb_to_color(pack.ui.border);
            move |_theme| container::Style {
                background: Some(surface.into()),
                border: Border {
                    color: border,
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..Default::default()
            }
        })
        .into()
}
