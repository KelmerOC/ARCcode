//! Two-level lazy Diff Viewer widget (`numstat` summary -> on-demand `gix` hunks + per-agent revert).

use arccode_core::sandbox::{DiffHunk, DiffLineKind, DiffNumstatEntry};
use arccode_core::ui_utils::ThemePackDef;
use iced::widget::{button, column, container, row, scrollable, text};
use iced::{Alignment, Border, Element, Font, Length};

use crate::app::Message;
use crate::i18n::Language;
use crate::themes::{btn_danger, btn_secondary, rgb_to_color};

/// Renders Level-1 `numstat` file list and Level-2 lazy hunks for the focused agent/file.
pub fn view<'a>(
    agent_id: &str,
    entries: &'a [DiffNumstatEntry],
    selected_file: Option<&'a str>,
    hunks: &'a [DiffHunk],
    lang: Language,
    pack: &ThemePackDef,
) -> Element<'a, Message> {
    let header = row![
        text(format!("Diffs ({agent_id}) · {} archivo(s)", entries.len()))
            .size(12)
            .color(rgb_to_color(pack.ui.accent))
            .width(Length::Fill),
        button(text(lang.t("diffs.revert_agent")).size(11))
            .padding([3, 10])
            .style(btn_danger(pack))
            .on_press(Message::RevertAgentDiffs),
        button(text(lang.t("settings.close")).size(11))
            .padding([3, 8])
            .style(btn_secondary(pack))
            .on_press(Message::ToggleDiffs),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut file_col = column![].spacing(4);
    if entries.is_empty() {
        file_col = file_col.push(
            text(lang.t("diffs.empty"))
                .size(11)
                .color(rgb_to_color(pack.ui.text_muted)),
        );
    } else {
        for entry in entries {
            let label = if entry.is_binary {
                format!("{} (binario)", entry.path)
            } else {
                format!("{} (+{} / -{})", entry.path, entry.added, entry.deleted)
            };
            let file_path = entry.path.clone();
            file_col = file_col.push(
                button(text(label).size(11))
                    .padding([3, 8])
                    .style(btn_secondary(pack))
                    .on_press(Message::LoadDiffHunks(file_path)),
            );
        }
    }

    let mut hunk_col = column![].spacing(3);
    if let Some(sel) = selected_file {
        hunk_col = hunk_col.push(
            text(format!("Hunks (`gix`): {sel}"))
                .size(11)
                .color(rgb_to_color(pack.ui.text_muted)),
        );
        for hunk in hunks {
            hunk_col = hunk_col.push(
                text(&hunk.header)
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(rgb_to_color(pack.ui.accent)),
            );
            for line in &hunk.lines {
                let (prefix, color) = match line.kind {
                    DiffLineKind::Context => (" ", pack.ui.text_muted),
                    DiffLineKind::Added => ("+", pack.ui.success),
                    DiffLineKind::Removed => ("-", pack.ui.danger),
                };
                hunk_col = hunk_col.push(
                    text(format!("{prefix}{}", line.text))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(rgb_to_color(color)),
                );
            }
        }
    }

    let content = row![
        scrollable(file_col)
            .width(Length::FillPortion(1))
            .height(Length::Fill),
        scrollable(hunk_col)
            .width(Length::FillPortion(2))
            .height(Length::Fill),
    ]
    .spacing(10)
    .height(Length::Fill);

    container(
        container(
            column![header, content]
                .spacing(6)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .padding(8)
        .width(Length::Fill)
        .height(Length::Fill)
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
    )
    .padding([0, 12])
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
