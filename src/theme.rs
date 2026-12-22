//! The colours the review card and the setup window share.

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

pub const BG: D2D1_COLOR_F = rgba(18, 19, 22, 1.0);
pub const FIELD: D2D1_COLOR_F = rgba(12, 13, 16, 1.0);
pub const INK: D2D1_COLOR_F = rgba(247, 245, 240, 1.0);
pub const TEXT: D2D1_COLOR_F = rgba(230, 228, 222, 1.0);
pub const MUTED: D2D1_COLOR_F = rgba(139, 138, 134, 1.0);
pub const SAGE: D2D1_COLOR_F = rgba(149, 184, 156, 1.0);
/// Text on a sage button.
pub const ON_SAGE: D2D1_COLOR_F = rgba(16, 19, 15, 1.0);
pub const FILL: D2D1_COLOR_F = rgba(255, 255, 255, 0.05);
pub const LINE: D2D1_COLOR_F = rgba(255, 255, 255, 0.10);
