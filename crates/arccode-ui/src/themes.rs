//! Theme presets and Zero-Chrome WCAG AA button styles (`OLED Black`, Zero-Chrome Dark, Editorial Light).

use arccode_core::ui_utils::{ButtonStyleTokens, Rgb, ThemePackDef};
use iced::theme::Palette;
use iced::widget::button;
use iced::{Border, Color};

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

fn style_from_tokens(
    tokens: ButtonStyleTokens,
    radius: f32,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style + 'static {
    let bg = rgb_to_color(tokens.background);
    let hover_bg = rgb_to_color(tokens.hover_background);
    let txt = rgb_to_color(tokens.text);
    let border_color = rgb_to_color(tokens.border);

    move |_theme, status| {
        let active_bg = match status {
            button::Status::Hovered | button::Status::Pressed => hover_bg,
            button::Status::Active | button::Status::Disabled => bg,
        };
        button::Style {
            background: Some(active_bg.into()),
            text_color: txt,
            border: Border {
                color: border_color,
                width: 1.0,
                radius: radius.into(),
            },
            ..Default::default()
        }
    }
}

/// Neutral tonal style for secondary actions (`+ Hilo`, `Paleta`, `Atajos`, `Voz`, `Ajustes`, `Cerrar`, etc.).
pub fn btn_secondary(
    pack: &ThemePackDef,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style + 'static {
    style_from_tokens(pack.secondary_button_tokens(), 6.0)
}

/// Accent style reserved exclusively for primary actions (`Enviar`).
pub fn btn_primary(
    pack: &ThemePackDef,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style + 'static {
    style_from_tokens(pack.primary_button_tokens(), 6.0)
}

/// Tab button style: neutral tonal when inactive, elevated tonal + accent border when active.
pub fn btn_tab(
    pack: &ThemePackDef,
    is_active: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style + 'static {
    let tokens = if is_active {
        pack.active_tab_tokens()
    } else {
        pack.secondary_button_tokens()
    };
    style_from_tokens(tokens, 6.0)
}

/// Toggle pill style: neutral when off, subtle active accent border when on.
pub fn btn_toggle(
    pack: &ThemePackDef,
    is_on: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style + 'static {
    let tokens = if is_on {
        pack.active_tab_tokens()
    } else {
        pack.secondary_button_tokens()
    };
    style_from_tokens(tokens, 6.0)
}

/// `Modo Build` pill style (WCAG AA validated).
pub fn btn_mode_build(
    pack: &ThemePackDef,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style + 'static {
    style_from_tokens(pack.mode_build_tokens(), 6.0)
}

/// `Modo Plan` pill style (warm neutral tonal + WCAG AA warning text, never blue background).
pub fn btn_mode_plan(
    pack: &ThemePackDef,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style + 'static {
    style_from_tokens(pack.mode_plan_tokens(), 6.0)
}

/// Danger tonal button (`Detener` / `Rechazar`).
pub fn btn_danger(
    pack: &ThemePackDef,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style + 'static {
    style_from_tokens(pack.danger_button_tokens(), 6.0)
}
