//! Interactive PTY `iced::widget::canvas` widget with visible `Shift+Esc` escape pill,
//! `ARCCODE_ENV=1` anti-nesting indicator, IME `Preedit` overlay, and strict key pass-through.

use arccode_core::sandbox::{TerminalColor, TerminalSnapshot};
use arccode_core::ui_utils::ThemePackDef;
use iced::keyboard::key::Named;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path};
use iced::widget::{button, column, container, row, text};
use iced::{
    Alignment, Border, Color, Element, Font, Length, Point, Rectangle, Size, keyboard, mouse,
};

use crate::app::Message;
use crate::i18n::Language;
use crate::themes::{btn_mode_build, btn_secondary, btn_toggle, rgb_to_color};

/// Monospace cell width in logical pixels used for grid layout and dynamic resize.
pub const CELL_WIDTH: f32 = 7.2;
/// Monospace cell height in logical pixels used for grid layout and dynamic resize.
pub const CELL_HEIGHT: f32 = 15.0;
/// Horizontal canvas padding in logical pixels.
pub const PADDING_X: f32 = 10.0;
/// Vertical canvas padding in logical pixels.
pub const PADDING_Y: f32 = 8.0;

/// Selectable interactive session profile in the PTY header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalSessionKind {
    #[default]
    Shell,
    OpenCode,
    Claude,
}

/// Computes `(cols, rows)` from the `Canvas` bounds using the monospace cell geometry.
pub fn compute_terminal_grid_size(width: f32, height: f32) -> (u16, u16) {
    let usable_w = (width - PADDING_X * 2.0).max(0.0);
    let usable_h = (height - PADDING_Y * 2.0).max(0.0);
    let cols = (usable_w / CELL_WIDTH).floor() as u16;
    let rows = (usable_h / CELL_HEIGHT).floor() as u16;
    (cols.max(20), rows.max(5))
}

/// Maps [`TerminalColor`] (ANSI 16, xterm 256, 24-bit RGB, or theme default) into `iced::Color`.
pub fn resolve_terminal_color(color: TerminalColor, pack: &ThemePackDef) -> Color {
    match color {
        TerminalColor::DefaultFg => rgb_to_color(pack.ui.text_primary),
        TerminalColor::DefaultBg => Color::from_rgb8(0x09, 0x0b, 0x10),
        TerminalColor::Rgb(r, g, b) => Color::from_rgb8(r, g, b),
        TerminalColor::Indexed(idx) => match idx {
            0 => Color::from_rgb8(0x18, 0x1a, 0x20),
            1 => Color::from_rgb8(0xe0, 0x6c, 0x75),
            2 => Color::from_rgb8(0x98, 0xc3, 0x79),
            3 => Color::from_rgb8(0xe5, 0xc0, 0x7b),
            4 => Color::from_rgb8(0x61, 0xaf, 0xef),
            5 => Color::from_rgb8(0xc6, 0x78, 0xdd),
            6 => Color::from_rgb8(0x56, 0xb6, 0xc2),
            7 => Color::from_rgb8(0xd7, 0xda, 0xe0),
            8 => Color::from_rgb8(0x5c, 0x63, 0x70),
            9 => Color::from_rgb8(0xff, 0x7b, 0x86),
            10 => Color::from_rgb8(0xb5, 0xe8, 0x90),
            11 => Color::from_rgb8(0xff, 0xd8, 0x8a),
            12 => Color::from_rgb8(0x79, 0xc0, 0xff),
            13 => Color::from_rgb8(0xda, 0x95, 0xf2),
            14 => Color::from_rgb8(0x72, 0xd4, 0xe0),
            15 => Color::from_rgb8(0xff, 0xff, 0xff),
            16..=231 => {
                let c = idx - 16;
                let r = c / 36;
                let g = (c % 36) / 6;
                let b = c % 6;
                let step = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                Color::from_rgb8(step(r), step(g), step(b))
            }
            232..=255 => {
                let v = 8 + (idx - 232) * 10;
                Color::from_rgb8(v, v, v)
            }
        },
    }
}

/// Converts an `iced` key press inside `FocusZone::EmbeddedTerminal` into raw VT100/ANSI bytes
/// so OpenCode, Claude, Vim, `cmd`, and PowerShell receive `Ctrl+C`, `Esc`, `Tab`, `DECCKM` arrows,
/// `Home`/`End`/`PageUp`/`PageDown`/`Delete`, and `F1-F4` intact.
pub fn pty_key_to_bytes(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    app_cursor_mode: bool,
) -> Option<Vec<u8>> {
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
        keyboard::Key::Named(Named::Delete) => Some(b"\x1b[3~".to_vec()),
        keyboard::Key::Named(Named::Space) => Some(vec![b' ']),
        keyboard::Key::Named(Named::ArrowUp) => Some(
            if app_cursor_mode {
                b"\x1bOA"
            } else {
                b"\x1b[A"
            }
            .to_vec(),
        ),
        keyboard::Key::Named(Named::ArrowDown) => Some(
            if app_cursor_mode {
                b"\x1bOB"
            } else {
                b"\x1b[B"
            }
            .to_vec(),
        ),
        keyboard::Key::Named(Named::ArrowRight) => Some(
            if app_cursor_mode {
                b"\x1bOC"
            } else {
                b"\x1b[C"
            }
            .to_vec(),
        ),
        keyboard::Key::Named(Named::ArrowLeft) => Some(
            if app_cursor_mode {
                b"\x1bOD"
            } else {
                b"\x1b[D"
            }
            .to_vec(),
        ),
        keyboard::Key::Named(Named::Home) => Some(
            if app_cursor_mode {
                b"\x1bOH"
            } else {
                b"\x1b[H"
            }
            .to_vec(),
        ),
        keyboard::Key::Named(Named::End) => Some(
            if app_cursor_mode {
                b"\x1bOF"
            } else {
                b"\x1b[F"
            }
            .to_vec(),
        ),
        keyboard::Key::Named(Named::PageUp) => Some(b"\x1b[5~".to_vec()),
        keyboard::Key::Named(Named::PageDown) => Some(b"\x1b[6~".to_vec()),
        keyboard::Key::Named(Named::F1) => Some(b"\x1bOP".to_vec()),
        keyboard::Key::Named(Named::F2) => Some(b"\x1bOQ".to_vec()),
        keyboard::Key::Named(Named::F3) => Some(b"\x1bOR".to_vec()),
        keyboard::Key::Named(Named::F4) => Some(b"\x1bOS".to_vec()),
        keyboard::Key::Character(s) => {
            if let Some(first) = s.chars().next()
                && ('\u{1}'..='\u{1a}').contains(&first)
            {
                return Some(vec![first as u8]);
            }
            if modifiers.control() && !modifiers.alt() {
                let ch = s.chars().next()?.to_ascii_lowercase();
                if ch.is_ascii_lowercase() {
                    let ctrl_byte = (ch as u8) - b'a' + 1;
                    return Some(vec![ctrl_byte]);
                }
                match ch {
                    '[' => return Some(vec![0x1b]),
                    '\\' => return Some(vec![0x1c]),
                    ']' => return Some(vec![0x1d]),
                    '^' | '6' => return Some(vec![0x1e]),
                    '_' | '-' => return Some(vec![0x1f]),
                    ' ' | '2' | '@' => return Some(vec![0x00]),
                    _ => {}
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

#[derive(Default)]
struct TerminalCanvasState {
    last_grid_size: Option<(u16, u16)>,
}

struct TerminalCanvasProgram<'a> {
    snapshot: Option<&'a TerminalSnapshot>,
    focused: bool,
    ime_preedit: Option<&'a str>,
    pack: ThemePackDef,
}

impl canvas::Program<Message> for TerminalCanvasProgram<'_> {
    type State = TerminalCanvasState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if let canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event
            && cursor.is_over(bounds)
            && !self.focused
        {
            return Some(canvas::Action::publish(Message::FocusTerminal));
        }

        if bounds.width > 40.0 && bounds.height > 40.0 {
            let size = compute_terminal_grid_size(bounds.width, bounds.height);
            if state.last_grid_size != Some(size) {
                state.last_grid_size = Some(size);
                return Some(canvas::Action::publish(Message::TerminalResized {
                    cols: size.0,
                    rows: size.1,
                }));
            }
        }
        None
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let base_bg = resolve_terminal_color(TerminalColor::DefaultBg, &self.pack);
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), base_bg);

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

        let default_fg = resolve_terminal_color(TerminalColor::DefaultFg, &self.pack);
        let muted = rgb_to_color(self.pack.ui.text_muted);

        if let Some(snap) = self.snapshot {
            let max_rows = ((bounds.height - PADDING_Y * 2.0) / CELL_HEIGHT).floor() as usize;
            let max_rows = max_rows.max(1);

            if !snap.styled_rows.is_empty() {
                for (row_idx, row) in snap.styled_rows.iter().take(max_rows).enumerate() {
                    let y = PADDING_Y + (row_idx as f32) * CELL_HEIGHT;
                    for span in &row.spans {
                        let x = PADDING_X + f32::from(span.start_col) * CELL_WIDTH;
                        let mut fg_color = resolve_terminal_color(span.fg, &self.pack);
                        let mut bg_color = resolve_terminal_color(span.bg, &self.pack);
                        if span.inverse {
                            std::mem::swap(&mut fg_color, &mut bg_color);
                        }
                        if span.dim {
                            fg_color.a *= 0.65;
                        }
                        if span.inverse || span.bg != TerminalColor::DefaultBg {
                            let span_cols = span.text.chars().count() as f32;
                            if span_cols > 0.0 {
                                frame.fill_rectangle(
                                    Point::new(x, y),
                                    Size::new(span_cols * CELL_WIDTH, CELL_HEIGHT),
                                    bg_color,
                                );
                            }
                        }
                        if !span.text.trim().is_empty() {
                            frame.fill_text(canvas::Text {
                                content: span.text.clone(),
                                position: Point::new(x, y),
                                color: fg_color,
                                size: 12.0.into(),
                                font: Font::MONOSPACE,
                                ..canvas::Text::default()
                            });
                        }
                    }
                }
            } else {
                let visible_rows = snap.lines.len().min(max_rows);
                for (idx, line) in snap.lines.iter().take(visible_rows).enumerate() {
                    if !line.is_empty() {
                        frame.fill_text(canvas::Text {
                            content: line.clone(),
                            position: Point::new(PADDING_X, PADDING_Y + (idx as f32) * CELL_HEIGHT),
                            color: default_fg,
                            size: 12.0.into(),
                            font: Font::MONOSPACE,
                            ..canvas::Text::default()
                        });
                    }
                }
            }

            let cursor_x = PADDING_X + f32::from(snap.cursor_col) * CELL_WIDTH;
            let cursor_y = PADDING_Y + f32::from(snap.cursor_row) * CELL_HEIGHT;
            if self.focused && snap.cursor_visible && cursor_y + CELL_HEIGHT <= bounds.height {
                frame.fill_rectangle(
                    Point::new(cursor_x, cursor_y),
                    Size::new(CELL_WIDTH, CELL_HEIGHT - 1.0),
                    Color {
                        a: 0.60,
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
                content: String::from("PTY lista. Pulsa 'Enfocar PTY' o selecciona una sesión."),
                position: Point::new(PADDING_X, PADDING_Y),
                color: muted,
                size: 12.0.into(),
                font: Font::MONOSPACE,
                ..canvas::Text::default()
            });
        }

        vec![frame.into_geometry()]
    }
}

/// Renders the embedded PTY panel with session selector (`Shell local`, `OpenCode`, `Claude`),
/// restart button, `ARCCODE_ENV=1` badge, and visible `Shift+Esc` escape pill.
pub fn view<'a>(
    snapshot: Option<&'a TerminalSnapshot>,
    focused: bool,
    ime_preedit: Option<&'a str>,
    active_session: TerminalSessionKind,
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
    let screen_tag = if snapshot.is_some_and(|s| s.alt_screen) {
        " · TUI"
    } else {
        ""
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
        text(format!("{title} · {env_badge}{screen_tag}"))
            .size(12)
            .color(rgb_to_color(pack.ui.accent))
            .width(Length::Fill),
        button(text(lang.t("pty.session_shell")).size(11))
            .padding([3, 8])
            .style(btn_toggle(
                pack,
                active_session == TerminalSessionKind::Shell
            ))
            .on_press(Message::SelectTerminalSession(TerminalSessionKind::Shell)),
        button(text(lang.t("pty.session_opencode")).size(11))
            .padding([3, 8])
            .style(btn_toggle(
                pack,
                active_session == TerminalSessionKind::OpenCode
            ))
            .on_press(Message::SelectTerminalSession(
                TerminalSessionKind::OpenCode
            )),
        button(text(lang.t("pty.session_claude")).size(11))
            .padding([3, 8])
            .style(btn_toggle(
                pack,
                active_session == TerminalSessionKind::Claude
            ))
            .on_press(Message::SelectTerminalSession(TerminalSessionKind::Claude)),
        button(text(lang.t("pty.restart")).size(11))
            .padding([3, 8])
            .style(btn_secondary(pack))
            .on_press(Message::RestartTerminal),
        focus_btn,
        button(text(lang.t("settings.close")).size(11))
            .padding([3, 8])
            .style(btn_secondary(pack))
            .on_press(Message::CloseTerminal),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let canvas_widget = Canvas::new(TerminalCanvasProgram {
        snapshot,
        focused,
        ime_preedit,
        pack: pack.clone(),
    })
    .width(Length::Fill)
    .height(Length::Fill);

    container(
        container(
            column![header, canvas_widget]
                .spacing(6)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .padding(8)
        .width(Length::Fill)
        .height(Length::Fill)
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
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
