//! Pure UI helpers: *Ink Nudge* WCAG AA auto-contrast, JSON themes, `ListNav`,
//! `TabState::Unbuilt`, and the `250 ms` anti-error approval guard.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::schema::SCHEMA_VERSION_V1;

/// Ink coverage factor used when nudging foreground colors toward target contrast.
pub const INK_COVERAGE: f64 = 0.92;

/// Minimum WCAG AA contrast ratio for normal text.
pub const WCAG_AA_TEXT_MIN: f64 = 4.5;

/// Minimum WCAG AA contrast ratio for UI chrome/components.
pub const WCAG_AA_UI_MIN: f64 = 3.0;

/// 8-bit sRGB color independent of any GUI crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Self = Self { r: 0, g: 0, b: 0 };
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
    };

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parses `#RRGGBB` or `RRGGBB` hex colors.
    pub fn from_hex(hex: &str) -> Option<Self> {
        let clean = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
        if clean.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&clean[0..2], 16).ok()?;
        let g = u8::from_str_radix(&clean[2..4], 16).ok()?;
        let b = u8::from_str_radix(&clean[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

fn channel_to_linear(c: u8) -> f64 {
    let s = f64::from(c) / 255.0;
    if s <= 0.03928 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Computes WCAG 2.1 relative luminance in `[0.0, 1.0]`.
pub fn relative_luminance(c: Rgb) -> f64 {
    0.2126 * channel_to_linear(c.r)
        + 0.7152 * channel_to_linear(c.g)
        + 0.0722 * channel_to_linear(c.b)
}

/// Computes WCAG 2.1 contrast ratio in `[1.0, 21.0]`.
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn lerp_rgb(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let mix = |ca: u8, cb: u8| -> u8 {
        (f64::from(ca) + (f64::from(cb) - f64::from(ca)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgb::new(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b))
}

/// Adjusts `fg` toward black or white until `contrast_ratio(fg, bg) >= min_contrast`.
pub fn ink_nudge(fg: Rgb, bg: Rgb, min_contrast: f64) -> Rgb {
    if contrast_ratio(fg, bg) >= min_contrast {
        return fg;
    }

    let target = if contrast_ratio(Rgb::WHITE, bg) >= contrast_ratio(Rgb::BLACK, bg) {
        Rgb::WHITE
    } else {
        Rgb::BLACK
    };

    // First try an ink-coverage-weighted nudge; if insufficient, binary-search exact t.
    let soft = lerp_rgb(fg, target, 1.0 - INK_COVERAGE);
    if contrast_ratio(soft, bg) >= min_contrast {
        return soft;
    }

    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut best = target;
    for _ in 0..20 {
        let mid = (lo + hi) * 0.5;
        let cand = lerp_rgb(fg, target, mid);
        if contrast_ratio(cand, bg) >= min_contrast {
            best = cand;
            hi = mid;
        } else {
            lo = mid;
        }
    }
    best
}

/// Core UI surface/text palette tokens for a theme pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeUiColors {
    pub background: Rgb,
    pub surface: Rgb,
    pub border: Rgb,
    pub text_primary: Rgb,
    pub text_muted: Rgb,
    pub accent: Rgb,
    pub success: Rgb,
    pub warning: Rgb,
    pub danger: Rgb,
}

/// Complete JSON-serializable theme pack (`ui`, `ansi` 0..15, `syntax`, `schema_version: 1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePackDef {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub is_dark: bool,
    pub ui: ThemeUiColors,
    pub ansi: Vec<Rgb>,
    pub syntax: BTreeMap<String, Rgb>,
}

impl ThemePackDef {
    /// Applies *Ink Nudge* WCAG AA validation across foreground, muted, and semantic tokens.
    pub fn validate_and_nudge(mut self) -> Self {
        self.ui.text_primary =
            ink_nudge(self.ui.text_primary, self.ui.background, WCAG_AA_TEXT_MIN);
        self.ui.text_muted = ink_nudge(self.ui.text_muted, self.ui.surface, WCAG_AA_TEXT_MIN);
        self.ui.accent = ink_nudge(self.ui.accent, self.ui.surface, WCAG_AA_UI_MIN);
        self.ui.success = ink_nudge(self.ui.success, self.ui.surface, WCAG_AA_UI_MIN);
        self.ui.warning = ink_nudge(self.ui.warning, self.ui.surface, WCAG_AA_UI_MIN);
        self.ui.danger = ink_nudge(self.ui.danger, self.ui.surface, WCAG_AA_UI_MIN);
        self.ui.border = ink_nudge(self.ui.border, self.ui.background, 1.35);
        for color in &mut self.ansi {
            *color = ink_nudge(*color, self.ui.background, WCAG_AA_UI_MIN);
        }
        for color in self.syntax.values_mut() {
            *color = ink_nudge(*color, self.ui.surface, WCAG_AA_TEXT_MIN);
        }
        self
    }

    /// Default Zero-Chrome Dark theme.
    pub fn preset_dark_zero_chrome() -> Self {
        Self {
            schema_version: SCHEMA_VERSION_V1,
            id: String::from("zero-chrome-dark"),
            name: String::from("Oscuro Zero-Chrome"),
            is_dark: true,
            ui: ThemeUiColors {
                background: Rgb::new(18, 20, 24),
                surface: Rgb::new(26, 29, 36),
                border: Rgb::new(56, 62, 74),
                text_primary: Rgb::new(236, 240, 246),
                text_muted: Rgb::new(158, 168, 184),
                accent: Rgb::new(96, 165, 250),
                success: Rgb::new(74, 222, 128),
                warning: Rgb::new(251, 191, 36),
                danger: Rgb::new(248, 113, 113),
            },
            ansi: default_ansi_palette(),
            syntax: default_syntax_palette(),
        }
        .validate_and_nudge()
    }

    /// True `#000000` solid OLED Black theme.
    pub fn preset_oled_black() -> Self {
        Self {
            schema_version: SCHEMA_VERSION_V1,
            id: String::from("oled-black"),
            name: String::from("OLED Black"),
            is_dark: true,
            ui: ThemeUiColors {
                background: Rgb::BLACK,
                surface: Rgb::new(10, 10, 12),
                border: Rgb::new(44, 44, 52),
                text_primary: Rgb::new(242, 244, 248),
                text_muted: Rgb::new(152, 160, 174),
                accent: Rgb::new(56, 189, 248),
                success: Rgb::new(74, 222, 128),
                warning: Rgb::new(250, 204, 21),
                danger: Rgb::new(248, 113, 113),
            },
            ansi: default_ansi_palette(),
            syntax: default_syntax_palette(),
        }
        .validate_and_nudge()
    }

    /// Editorial Light theme.
    pub fn preset_light_editorial() -> Self {
        Self {
            schema_version: SCHEMA_VERSION_V1,
            id: String::from("editorial-light"),
            name: String::from("Claro Editorial"),
            is_dark: false,
            ui: ThemeUiColors {
                background: Rgb::new(248, 249, 251),
                surface: Rgb::new(255, 255, 255),
                border: Rgb::new(190, 198, 210),
                text_primary: Rgb::new(24, 28, 36),
                text_muted: Rgb::new(82, 92, 108),
                accent: Rgb::new(37, 99, 235),
                success: Rgb::new(21, 128, 61),
                warning: Rgb::new(161, 98, 7),
                danger: Rgb::new(185, 28, 28),
            },
            ansi: vec![
                Rgb::new(30, 34, 42),
                Rgb::new(185, 28, 28),
                Rgb::new(21, 128, 61),
                Rgb::new(146, 64, 14),
                Rgb::new(29, 78, 216),
                Rgb::new(126, 34, 206),
                Rgb::new(14, 116, 144),
                Rgb::new(71, 85, 105),
            ],
            syntax: BTreeMap::from([
                (String::from("keyword"), Rgb::new(29, 78, 216)),
                (String::from("string"), Rgb::new(21, 128, 61)),
                (String::from("comment"), Rgb::new(82, 92, 108)),
            ]),
        }
        .validate_and_nudge()
    }
}

fn default_ansi_palette() -> Vec<Rgb> {
    vec![
        Rgb::new(138, 148, 166),
        Rgb::new(248, 113, 113),
        Rgb::new(74, 222, 128),
        Rgb::new(250, 204, 21),
        Rgb::new(96, 165, 250),
        Rgb::new(192, 132, 252),
        Rgb::new(34, 211, 238),
        Rgb::new(226, 232, 240),
    ]
}

fn default_syntax_palette() -> BTreeMap<String, Rgb> {
    BTreeMap::from([
        (String::from("keyword"), Rgb::new(147, 197, 253)),
        (String::from("string"), Rgb::new(134, 239, 172)),
        (String::from("comment"), Rgb::new(156, 163, 175)),
    ])
}

/// Pure keyboard list cursor navigation state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ListNav {
    pub selected: usize,
}

impl ListNav {
    pub fn move_next(&mut self, len: usize) {
        if len == 0 {
            self.selected = 0;
        } else {
            self.selected = (self.selected + 1) % len;
        }
    }

    pub fn move_prev(&mut self, len: usize) {
        if len == 0 {
            self.selected = 0;
        } else if self.selected == 0 {
            self.selected = len - 1;
        } else {
            self.selected -= 1;
        }
    }

    pub fn clamp(&mut self, len: usize) {
        if len == 0 {
            self.selected = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }
}

/// Lazy tab state keeping inactive saved tabs unbuilt (`TabState::Unbuilt`) until focused.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TabState<T> {
    #[default]
    Unbuilt,
    Built(T),
}

impl<T> TabState<T> {
    pub fn is_built(&self) -> bool {
        matches!(self, Self::Built(_))
    }

    pub fn get_or_init<F>(&mut self, init: F) -> &mut T
    where
        F: FnOnce() -> T,
    {
        if matches!(self, Self::Unbuilt) {
            *self = Self::Built(init());
        }
        match self {
            Self::Built(inner) => inner,
            Self::Unbuilt => unreachable!(),
        }
    }
}

/// 250 ms anti-error dwell guard applied to both Approve and Reject decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApprovalGuard {
    pub min_dwell_ms: u64,
    item_shown_at_ms: u64,
}

impl Default for ApprovalGuard {
    fn default() -> Self {
        Self {
            min_dwell_ms: 250,
            item_shown_at_ms: 0,
        }
    }
}

impl ApprovalGuard {
    pub fn on_item_changed(&mut self, now_ms: u64) {
        self.item_shown_at_ms = now_ms;
    }

    pub fn can_decide(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.item_shown_at_ms) >= self.min_dwell_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_nudge_enforces_wcag_aa_on_custom_and_oled_themes() {
        let low_contrast = ink_nudge(Rgb::new(40, 40, 40), Rgb::BLACK, WCAG_AA_TEXT_MIN);
        assert!(contrast_ratio(low_contrast, Rgb::BLACK) >= WCAG_AA_TEXT_MIN);

        for theme in [
            ThemePackDef::preset_dark_zero_chrome(),
            ThemePackDef::preset_oled_black(),
            ThemePackDef::preset_light_editorial(),
        ] {
            assert!(contrast_ratio(theme.ui.text_primary, theme.ui.background) >= WCAG_AA_TEXT_MIN);
            assert!(contrast_ratio(theme.ui.text_muted, theme.ui.surface) >= WCAG_AA_TEXT_MIN);
            assert!(contrast_ratio(theme.ui.accent, theme.ui.surface) >= WCAG_AA_UI_MIN);
        }
    }

    #[test]
    fn tab_state_lazy_and_approval_guard_250ms() {
        let mut tab: TabState<String> = TabState::Unbuilt;
        assert!(!tab.is_built());
        assert_eq!(tab.get_or_init(|| String::from("built")), "built");
        assert!(tab.is_built());

        let mut guard = ApprovalGuard::default();
        guard.on_item_changed(1_000);
        assert!(!guard.can_decide(1_150));
        assert!(guard.can_decide(1_250));
    }
}
