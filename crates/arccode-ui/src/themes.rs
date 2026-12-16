//! Theme presets validated with *Ink Nudge* WCAG AA (`OLED Black`, Zero-Chrome Dark, Editorial Light).

use arccode_core::ui_utils::{Rgb, ThemePackDef};
use iced::Color;
use iced::theme::Palette;

/// Built-in MVP themes switchable live from Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeChoice {
    #[default]
    DarkZeroChrome,
    OledBlack,
    LightEditorial,
}

impl ThemeChoice {
    pub const ALL: [Self; 3] = [Self::DarkZeroChrome, Self::OledBlack, Self::LightEditorial];

    pub fn next(self) -> Self {
        match self {
            Self::DarkZeroChrome => Self::OledBlack,
            Self::OledBlack => Self::LightEditorial,
            Self::LightEditorial => Self::DarkZeroChrome,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DarkZeroChrome => "Oscuro Zero-Chrome",
            Self::OledBlack => "OLED Black (#000000)",
            Self::LightEditorial => "Claro Editorial",
        }
    }

    /// Returns the *Ink Nudge* WCAG AA validated [`ThemePackDef`].
    pub fn theme_pack(self) -> ThemePackDef {
        match self {
            Self::DarkZeroChrome => ThemePackDef::preset_dark_zero_chrome(),
            Self::OledBlack => ThemePackDef::preset_oled_black(),
            Self::LightEditorial => ThemePackDef::preset_light_editorial(),
        }
    }

    /// Converts the validated [`ThemePackDef`] into an [`iced::Theme`].
    pub fn to_iced_theme(self) -> iced::Theme {
        let pack = self.theme_pack();
        let palette = Palette {
            background: rgb_to_color(pack.ui.background),
            text: rgb_to_color(pack.ui.text_primary),
            primary: rgb_to_color(pack.ui.accent),
            success: rgb_to_color(pack.ui.success),
            warning: rgb_to_color(pack.ui.warning),
            danger: rgb_to_color(pack.ui.danger),
        };
        iced::Theme::custom(pack.name, palette)
    }
}

pub fn rgb_to_color(c: Rgb) -> Color {
    Color::from_rgb8(c.r, c.g, c.b)
}
