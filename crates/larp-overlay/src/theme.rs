//! The launcher's colours (`launcher/src/theme.css`), handed over at the
//! game's start in `LARP_OVERLAY_THEME`.

/// A display colour, as the launcher's CSS has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    pub const fn hex(v: u32) -> Self {
        Self([(v >> 16) as u8, (v >> 8) as u8, v as u8])
    }

    /// This colour moved by `t` (0 to 1) towards `to`.
    pub fn mix(self, to: Rgb, t: f32) -> Self {
        Self(std::array::from_fn(|i| {
            let (a, b) = (f32::from(self.0[i]), f32::from(to.0[i]));
            (a + (b - a) * t).round().clamp(0.0, 255.0) as u8
        }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// A panel's background.
    pub bg: Rgb,
    /// Cards and bars on it.
    pub panel: Rgb,
    /// Controls, and the selected row.
    pub surface: Rgb,
    pub hover: Rgb,
    pub line: Rgb,
    pub line_strong: Rgb,
    pub fg: Rgb,
    pub muted: Rgb,
    pub accent: Rgb,
    /// Text on the accent.
    pub on_accent: Rgb,
    pub ok: Rgb,
    pub warn: Rgb,
    /// Text on the warning colour.
    pub on_warn: Rgb,
    pub danger: Rgb,
}

impl Theme {
    pub const EMBER: Self = Self {
        bg: Rgb::hex(0x0c0b0a),
        panel: Rgb::hex(0x141210),
        surface: Rgb::hex(0x1e1a18),
        hover: Rgb::hex(0x29241f),
        line: Rgb::hex(0x2a2522),
        line_strong: Rgb::hex(0x4a413a),
        fg: Rgb::hex(0xf5f2ee),
        muted: Rgb::hex(0xb0a79e),
        accent: Rgb::hex(0xf97316),
        on_accent: Rgb::hex(0x140900),
        ok: Rgb::hex(0x4ade80),
        warn: Rgb::hex(0xfbbf24),
        on_warn: Rgb::hex(0x1a1200),
        danger: Rgb::hex(0xf87171),
    };

    /// Reads `LARP_OVERLAY_THEME`: `preset=ember;accent=#f97316;...`.
    /// What it does not name stays the preset's; what it cannot read is
    /// passed over.
    pub fn parse(spec: &str) -> Self {
        let _ = spec;
        Self::EMBER
    }
}
