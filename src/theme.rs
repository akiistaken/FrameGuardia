//! FrameGuard — IQON "Neo's Noir" Design Tokens (matched 1:1 with ui/styles.css)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// Win32 GDI COLORREF (0x00BBGGRR)
    pub const fn colorref(self) -> u32 {
        (self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16)
    }

    /// 32-bit BGRA pixel value (non-premultiplied)
    pub const fn bgra_opaque(self) -> u32 {
        (self.b as u32)
            | ((self.g as u32) << 8)
            | ((self.r as u32) << 16)
            | (0xFFu32 << 24)
    }

    /// Linearly interpolate between two colors (t in 0.0..=1.0)
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        Self {
            r: (self.r as f32 * inv + other.r as f32 * t).round() as u8,
            g: (self.g as f32 * inv + other.g as f32 * t).round() as u8,
            b: (self.b as f32 * inv + other.b as f32 * t).round() as u8,
            a: (self.a as f32 * inv + other.a as f32 * t).round() as u8,
        }
    }
}

// Surfaces
pub const BG_WINDOW: Color = Color::rgb(0x0B, 0x0C, 0x0E);
pub const BG_SIDEBAR: Color = Color::rgb(0x0E, 0x0F, 0x12);
pub const BG_CARD: Color = Color::rgb(0x13, 0x14, 0x17);
pub const BG_INSET: Color = Color::rgb(0x0D, 0x0E, 0x11);
pub const BG_PILL: Color = Color::rgb(0x1B, 0x1D, 0x22);
pub const BG_PILL_HOVER: Color = Color::rgb(0x24, 0x27, 0x2F);
pub const BG_TRACK: Color = Color::rgb(0x25, 0x28, 0x2E);

// Borders
pub const BORDER_WINDOW: Color = Color::rgb(0x26, 0x29, 0x30);
pub const BORDER: Color = Color::rgb(0x20, 0x23, 0x29);
pub const BORDER_STRONG: Color = Color::rgb(0x2C, 0x30, 0x38);
pub const BORDER_EMERALD: Color = Color::rgba(16, 185, 129, 108);
pub const BORDER_AMBER: Color = Color::rgba(245, 158, 11, 128);

// Typography
pub const TEXT_PRIMARY: Color = Color::rgb(0xF4, 0xF5, 0xF7);
pub const TEXT_SECONDARY: Color = Color::rgb(0x9C, 0xA3, 0xAF);
pub const TEXT_MUTED: Color = Color::rgb(0x76, 0x7E, 0x8C);
pub const TEXT_EMERALD_INK: Color = Color::rgb(0x05, 0x22, 0x16);

// Semantic Accents
pub const EMERALD: Color = Color::rgb(0x10, 0xB9, 0x81);
pub const EMERALD_BRIGHT: Color = Color::rgb(0x16, 0xC7, 0x84);
pub const EMERALD_HOVER: Color = Color::rgb(0x20, 0xD6, 0x92);
pub const CYAN: Color = Color::rgb(0x38, 0xBD, 0xF8);
pub const VIOLET: Color = Color::rgb(0xA8, 0x55, 0xF7);
pub const AMBER: Color = Color::rgb(0xF5, 0x9E, 0x0B);
pub const RED: Color = Color::rgb(0xEF, 0x44, 0x44);
pub const DOT_MUTED: Color = Color::rgb(0x52, 0x58, 0x66);
pub const WHITE: Color = Color::rgb(0xFF, 0xFF, 0xFF);

// Layout Radii
pub const RADIUS_CARD: f32 = 14.0;
pub const RADIUS_SM: f32 = 9.0;
pub const RADIUS_NAV: f32 = 10.0;

// Accent Color Presets for Overlay Customizer
pub const OVERLAY_ACCENT_PRESETS: &[(&str, &str)] = &[
    ("Emerald", "#16c784"),
    ("Cyan", "#38bdf8"),
    ("Violet", "#a855f7"),
    ("Amber", "#f59e0b"),
    ("Rose", "#f43f5e"),
    ("White", "#f4f5f7"),
];

// High-Contrast Esports Color Presets for Crosshair
pub const CROSSHAIR_COLOR_PRESETS: &[(&str, &str)] = &[
    ("Green", "#00ff66"),
    ("Cyan", "#00f0ff"),
    ("White", "#ffffff"),
    ("Red", "#ff2e4d"),
    ("Yellow", "#ffe600"),
    ("Magenta", "#ff00e5"),
];
