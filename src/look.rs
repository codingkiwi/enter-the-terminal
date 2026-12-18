//! The retro look: how strong each effect is and which phosphor colour is used.
//! These are fixed presets for now; the config file will make them adjustable.

use serde::Deserialize;

use crate::config::{Config, Effects};
use crate::palette;

/// How much of the CRT treatment is applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FxLevel {
    /// No effects and no tint: plain, sharp output.
    Off,
    /// Glow, faint scanlines and vignette. Text stays pixel-sharp and nothing animates.
    Clean,
    /// Adds screen curvature, colour fringing, flicker, noise and a rolling scan band.
    Crt,
}

impl FxLevel {
    pub fn next(self) -> Self {
        match self {
            Self::Clean => Self::Crt,
            Self::Crt => Self::Off,
            Self::Off => Self::Clean,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Clean => "CLEAN",
            Self::Crt => "CRT",
        }
    }

    /// True when the picture changes over time and needs continuous redraws.
    pub fn animated(self) -> bool {
        self == Self::Crt
    }
}

/// Screen phosphor. All but `Color` squeeze the whole colour wheel into a
/// narrow band around one hue, so the screen reads as a single colour while
/// different colours stay distinguishable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phosphor {
    Green,
    Amber,
    Ice,
    /// No tint: programs show their real colours.
    #[serde(alias = "colour")]
    Color,
}

impl Phosphor {
    pub fn next(self) -> Self {
        match self {
            Self::Green => Self::Amber,
            Self::Amber => Self::Ice,
            Self::Ice => Self::Color,
            Self::Color => Self::Green,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Green => "GREEN",
            Self::Amber => "AMBER",
            Self::Ice => "ICE",
            Self::Color => "COLOR",
        }
    }

    /// Which palette theme carries this phosphor's hue.
    pub fn theme(self) -> usize {
        match self {
            Self::Green | Self::Color => palette::GREEN,
            Self::Amber => palette::AMBER,
            Self::Ice => palette::ICE,
        }
    }

    /// Hue (0-1), how much of the colour wheel survives around it, the
    /// saturation given to greys and whites, and how strongly all this applies.
    fn tint(self) -> [f32; 4] {
        match self {
            Self::Green => [0.38, 0.35, 0.65, 1.0],
            Self::Amber => [0.103, 0.35, 0.75, 1.0],
            Self::Ice => [0.553, 0.35, 0.42, 1.0],
            Self::Color => [0.0, 1.0, 0.0, 0.0],
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub fx: FxLevel,
    pub phosphor: Phosphor,
    /// Per-effect strength multipliers from the settings file.
    pub effects: Effects,
}

/// Values handed to the final shader pass. Field order matches `Params` in
/// `post.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ShaderParams {
    pub resolution: [f32; 2],
    pub time: f32,
    pub curvature: f32,
    pub scanline: f32,
    pub glow: f32,
    pub vignette: f32,
    pub flicker: f32,
    pub noise: f32,
    pub tint_amount: f32,
    pub scan_period: f32,
    pub aberration: f32,
    /// Hue, hue-range kept, minimum saturation, unused.
    pub tint: [f32; 4],
}

impl Look {
    pub fn from_config(config: &Config) -> Self {
        Self { fx: config.look.fx, phosphor: config.look.phosphor, effects: config.effects }
    }

    /// Start-up overrides: `HACKTERM_FX` (off, clean, crt) and
    /// `HACKTERM_PHOSPHOR` (green, amber, ice, color) win over the settings file.
    pub fn with_env_overrides(mut self) -> Self {
        let var = |name: &str| std::env::var(name).map(|v| v.to_ascii_lowercase());
        match var("HACKTERM_FX").as_deref() {
            Ok("off") => self.fx = FxLevel::Off,
            Ok("clean") => self.fx = FxLevel::Clean,
            Ok("crt") => self.fx = FxLevel::Crt,
            _ => {}
        }
        match var("HACKTERM_PHOSPHOR").as_deref() {
            Ok("green") => self.phosphor = Phosphor::Green,
            Ok("amber") => self.phosphor = Phosphor::Amber,
            Ok("ice") => self.phosphor = Phosphor::Ice,
            Ok("color" | "colour") => self.phosphor = Phosphor::Color,
            _ => {}
        }
        self
    }

    pub fn shader_params(&self, width: u32, height: u32, scale: f32, time: f32) -> ShaderParams {
        let [hue, keep, saturation, tint_amount] = self.phosphor.tint();
        let mut params = ShaderParams {
            resolution: [width as f32, height as f32],
            time,
            curvature: 0.0,
            scanline: 0.0,
            glow: 0.0,
            vignette: 0.0,
            flicker: 0.0,
            noise: 0.0,
            tint_amount,
            scan_period: (3.0 * scale).round().max(2.0),
            aberration: 0.0,
            tint: [hue, keep, saturation, 0.0],
        };
        match self.fx {
            FxLevel::Off => params.tint_amount = 0.0,
            FxLevel::Clean => {
                params.scanline = 0.14;
                params.glow = 0.45;
                params.vignette = 0.3;
            }
            FxLevel::Crt => {
                params.curvature = 0.012;
                params.scanline = 0.3;
                params.glow = 0.75;
                params.vignette = 0.5;
                params.flicker = 0.025;
                params.noise = 0.035;
                params.aberration = 0.6 * scale;
            }
        }
        let e = &self.effects;
        params.glow *= e.glow;
        params.scanline = (params.scanline * e.scanlines).min(1.0);
        params.vignette *= e.vignette;
        params.curvature *= e.curvature;
        params.flicker *= e.flicker;
        params.noise *= e.noise;
        params.aberration *= e.fringing;
        params
    }
}
