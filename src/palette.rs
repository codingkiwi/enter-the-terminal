//! Default colours. The terminal can override any slot at runtime (OSC 4/10/11);
//! these are the fallbacks used when it has not.

use std::sync::atomic::{AtomicUsize, Ordering};

pub type Rgb = [u8; 3];

pub const BACKGROUND: Rgb = [0x03, 0x08, 0x05];

/// The colours that carry the phosphor hue: default text, cursor and HUD.
pub struct Theme {
    pub foreground: Rgb,
    pub cursor: Rgb,
    pub hud_dim: Rgb,
    pub hud_bright: Rgb,
}

pub const GREEN: usize = 0;
pub const AMBER: usize = 1;
pub const ICE: usize = 2;

const THEMES: [Theme; 3] = [
    Theme {
        foreground: [0x4a, 0xf2, 0x7a],
        cursor: [0x9c, 0xff, 0xb4],
        hud_dim: [0x1f, 0x8a, 0x48],
        hud_bright: [0x7d, 0xff, 0x9e],
    },
    Theme {
        foreground: [0xff, 0xb4, 0x3a],
        cursor: [0xff, 0xd8, 0x8a],
        hud_dim: [0x8a, 0x5a, 0x14],
        hud_bright: [0xff, 0xd0, 0x70],
    },
    Theme {
        foreground: [0x8f, 0xdc, 0xff],
        cursor: [0xd0, 0xf2, 0xff],
        hud_dim: [0x2a, 0x6c, 0x8a],
        hud_bright: [0xb8, 0xec, 0xff],
    },
];

static THEME: AtomicUsize = AtomicUsize::new(GREEN);

pub fn set_theme(theme: usize) {
    THEME.store(theme.min(THEMES.len() - 1), Ordering::Relaxed);
}

fn theme() -> &'static Theme {
    &THEMES[THEME.load(Ordering::Relaxed)]
}

pub fn foreground() -> Rgb {
    theme().foreground
}

pub fn cursor() -> Rgb {
    theme().cursor
}

pub fn hud_dim() -> Rgb {
    theme().hud_dim
}

pub fn hud_bright() -> Rgb {
    theme().hud_bright
}

const ANSI: [Rgb; 16] = [
    [0x0a, 0x14, 0x0d], // black
    [0xff, 0x4d, 0x5e], // red
    [0x3d, 0xe0, 0x6c], // green
    [0xe6, 0xd3, 0x4a], // yellow
    [0x3f, 0xa7, 0xff], // blue
    [0xd0, 0x6c, 0xff], // magenta
    [0x2e, 0xe6, 0xd0], // cyan
    [0xb8, 0xd8, 0xc0], // white
    [0x3f, 0x5c, 0x47], // bright black
    [0xff, 0x7a, 0x86], // bright red
    [0x7d, 0xff, 0x9e], // bright green
    [0xff, 0xee, 0x7a], // bright yellow
    [0x7c, 0xc4, 0xff], // bright blue
    [0xe2, 0x9d, 0xff], // bright magenta
    [0x7a, 0xff, 0xee], // bright cyan
    [0xea, 0xff, 0xf0], // bright white
];

pub fn dim(c: Rgb) -> Rgb {
    [
        (c[0] as u16 * 2 / 3) as u8,
        (c[1] as u16 * 2 / 3) as u8,
        (c[2] as u16 * 2 / 3) as u8,
    ]
}

/// Colour for a slot in alacritty_terminal's 269-entry colour table.
pub fn default_color(index: usize) -> Rgb {
    match index {
        0..=15 => ANSI[index],
        16..=231 => {
            let i = index - 16;
            let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            [level(i / 36), level((i / 6) % 6), level(i % 6)]
        }
        232..=255 => {
            let v = (8 + (index - 232) * 10) as u8;
            [v, v, v]
        }
        256 => foreground(),
        257 => BACKGROUND,
        258 => cursor(),
        259..=266 => dim(ANSI[index - 259]),
        267 => ANSI[15],
        268 => dim(foreground()),
        _ => foreground(),
    }
}

/// 0-255 to 0-1. The surface is not sRGB-encoded, so values pass through as they are.
pub fn unit(c: Rgb) -> [f32; 4] {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0]
}
