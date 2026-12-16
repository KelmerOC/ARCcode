//! Interactive PTY `iced::widget::canvas` widget with visible `Shift+Esc` escape pill,
//! `ARCCODE_ENV=1` anti-nesting indicator, IME `Preedit` overlay, and strict key pass-through.

use arccode_core::sandbox::TerminalSnapshot;
use arccode_core::ui_utils::ThemePackDef;
use iced::keyboard::key::Named;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path};
use iced::widget::{button, column, container, row, text};
use iced::{
    Alignment, Border, Color, Element, Font, Length, Point, Rectangle, Size, keyboard, mouse,
};

use crate::app::Message;
use crate::i18n::Language;
use crate::themes::{btn_mode_build, btn_secondary, rgb_to_color};

/// Converts an `iced` key press inside `FocusZone::EmbeddedTerminal` into raw VT100/ANSI bytes
/// so Vim, Lazygit, `tmux`, and CLIs receive `Ctrl+C`, `Esc`, `Tab`, `F1-F4`, and arrows intact.
pub fn pty_key_to_bytes(key: &keyboard::Key, modifiers: keyboard::Modifiers) -> Option<Vec<u8>> {
    match key.as_ref() {
        keyboard::Key::Named(Named::Escape) => Some(vec![0x1b]),
        keyboard::Key::Named(Named::Tab) => {
            if modifiers.shift() {
                Some(b"\x1b[Z".to_vec())
            } else {
                Some(vec![b'\t'])
            }
        }
        keyboard::Key::Named(Named::Enter) => Some(vec![b'\r']),
        keyboard::Key::Named(Named::Backspace) => Some(vec![0x7f]),
        keyboard::Key::Named(Named::Space) => Some(vec![b' ']),
        keyboard::Key::Named(Named::ArrowUp) => Some(b"\x1b[A".to_vec()),
        keyboard::Key::Named(Named::ArrowDown) => Some(b"\x1b[B".to_vec()),
        keyboard::Key::Named(Named::ArrowRight) => Some(b"\x1b[C".to_vec()),
        keyboard::Key::Named(Named::ArrowLeft) => Some(b"\x1b[D".to_vec()),
        keyboard::Key::Named(Named::Home) => Some(b"\x1b[H".to_vec()),
        keyboard::Key::Named(Named::End) => Some(b"\x1b[F".to_vec()),
        keyboard::Key::Named(Named::F1) => Some(b"\x1bOP".to_vec()),
        keyboard::Key::Named(Named::F2) => Some(b"\x1bOQ".to_vec()),
        keyboard::Key::Named(Named::F3) => Some(b"\x1bOR".to_vec()),
        keyboard::Key::Named(Named::F4) => Some(b"\x1bOS".to_vec()),
        keyboard::Key::Character(s) => {
            if modifiers.control() && !modifiers.alt() {
                let ch = s.chars().next()?.to_ascii_lowercase();
                if ch.is_ascii_lowercase() {
                    let ctrl_byte = (ch as u8) - b'a' + 1;
                    return Some(vec![ctrl_byte]);
                }
            }
            if modifiers.alt() && !modifiers.control() {
                let mut out = vec![0x1b];
                out.extend_from_slice(s.as_bytes());
                return Some(out);
            }
            Some(s.as_bytes().to_vec())
        }
        _ => None,
    }
}

struct TerminalCanvasProgram<'a> {
    snapshot: Option<&'a TerminalSnapshot>,
    focused: bool,
    ime_preedit: Option<&'a str>,
    pack: ThemePackDef,
}

impl canvas::Program<Message> for TerminalCanvasProgram<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let bg = Color::from_rgb8(0x09, 0x0b, 0x10);
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), bg);

        let border_color = if self.focused {
            rgb_to_color(self.pack.ui.accent)
        } else {
            rgb_to_color(self.pack.ui.border)
        };
        let border = Path::rectangle(
            Point::new(0.5, 0.5),
            Size::new(
                (bounds.width - 1.0).max(1.0),
                (bounds.height - 1.0).max(1.0),
            ),
        );
        frame.stroke(
            &border,
            canvas::Stroke::default()
                .with_color(border_color)
                .with_width(if self.focused { 1.5 } else { 1.0 }),
        );

        let fg = rgb_to_color(self.pack.ui.text_primary);
        let muted = rgb_to_color(self.pack.ui.text_muted);
        let line_height = 15.0_f32;
        let padding_x = 10.0_f32;
        let padding_y = 8.0_f32;

        if let Some(snap) = self.snapshot {
            let max_rows = ((bounds.height - padding_y * 2.0) / line_height).floor() as usize;
            let visible_rows = snap.lines.len().min(max_rows.max(1));
            for (idx, line) in snap.lines.iter().take(visible_rows).enumerate() {
                if !line.is_empty() {
                    frame.fill_text(canvas::Text {
                        content: line.clone(),
                        position: Point::new(padding_x, padding_y + (idx as f32) * line_height),
                        color: fg,
                        size: 12.0.into(),
                        font: Font::MONOSPACE,
                        ..canvas::Text::default()
                    });
                }
            }

            let cursor_x = padding_x + f32::from(snap.cursor_col) * 7.2;
            let cursor_y = padding_y + f32::from(snap.cursor_row) * line_height;
            if self.focused && cursor_y + line_height <= bounds.height {
                frame.fill_rectangle(
                    Point::new(cursor_x, cursor_y),
                    Size::new(7.2, line_height - 1.0),
                    Color {
                        a: 0.55,
                        ..rgb_to_color(self.pack.ui.accent)
                    },
                );
            }

            if let Some(preedit) = self.ime_preedit.filter(|s| !s.is_empty()) {
                frame.fill_text(canvas::Text {
                    content: format!("[IME: {preedit}]"),
                    position: Point::new(cursor_x, cursor_y),
                    color: rgb_to_color(self.pack.ui.warning),
                    size: 12.0.into(),
                    font: Font::MONOSPACE,
                    ..canvas::Text::default()
                });
            }
        } else {
            frame.fill_text(canvas::Text {
                content: String::from("PTY lista. Pulsa 'Enfocar PTY' o lanza un CLI piloto."),
                position: Point::new(padding_x, padding_y),
                color: muted,
                size: 12.0.into(),
                font: Font::MONOSPACE,
                ..canvas::Text::default()
            });
        }

        vec![frame.into_geometry()]
    }
}

/// Renders the embedded PTY panel with `ARCCODE_ENV=1` badge and visible `Shift+Esc` escape pill.
pub fn view<'a>(
    snapshot: Option<&'a TerminalSnapshot>,
    focused: bool,
    ime_preedit: Option<&'a str>,
    lang: Language,
    pack: &ThemePackDef,
) -> Element<'a, Message> {
    let title = snapshot
        .map(|s| s.title.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or("Terminal PTY");

    let env_badge = if snapshot.is_none_or(|s| s.arccode_env_active) {
        "ARCCODE_ENV=1"
    } else {
        "PTY"
    };

    let focus_btn = if focused {
        button(text(lang.t("pty.escape_pill")).size(11))
            .padding([3, 10])
            .style(btn_mode_build(pack))
            .on_press(Message::ExitTerminalFocus)
    } else {
        button(text(lang.t("pty.focus")).size(11))
            .padding([3, 10])
            .style(btn_secondary(pack))
            .on_press(Message::FocusTerminal)
    };

    let header = row![
        text(format!("{title} · {env_badge}"))
            .size(12)
            .color(rgb_to_color(pack.ui.accent))
            .width(Length::Fill),
        focus_btn,
        button(text(lang.t("settings.close")).size(11))
            .padding([3, 8])
            .style(btn_secondary(pack))
            .on_press(Message::ToggleTerminal),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let canvas_widget = Canvas::new(TerminalCanvasProgram {
        snapshot,
        focused,
        ime_preedit,
        pack: pack.clone(),
    })
    .width(Length::Fill)
    .height(Length::Fixed(210.0));

    container(
        container(column![header, canvas_widget].spacing(6))
            .padding(8)
            .width(Length::Fill)
            .style({
                let surface = rgb_to_color(pack.ui.surface);
                let border = rgb_to_color(if focused {
                    pack.ui.accent
                } else {
                    pack.ui.border
                });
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
    .into()
}
