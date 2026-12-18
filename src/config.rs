//! The settings file. Every key is optional; anything left out keeps its
//! default. The file is re-read while the app runs, so saving it applies
//! font and look changes at once (shell settings apply to the next launch).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Deserialize;

use crate::look::{FxLevel, Phosphor};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub font: Font,
    pub look: LookConfig,
    pub effects: Effects,
    pub shell: Shell,
    pub terminal: Terminal,
    pub sound: SoundConfig,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Font {
    /// Font family name. Empty picks the first installed of the built-in list.
    pub family: String,
    /// Size in points.
    pub size: f32,
    /// Line height as a multiple of the font size.
    pub line_height: f32,
}

impl Default for Font {
    fn default() -> Self {
        Self { family: String::new(), size: 11.5, line_height: 1.3 }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LookConfig {
    pub fx: FxLevel,
    pub phosphor: Phosphor,
    /// Play the start-up readout.
    pub boot: bool,
}

impl Default for LookConfig {
    fn default() -> Self {
        Self { fx: FxLevel::Clean, phosphor: Phosphor::Green, boot: true }
    }
}

/// Strength of each effect as a multiple of its designed value: 1.0 leaves it
/// alone, 0.0 removes it, 2.0 doubles it.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Effects {
    pub glow: f32,
    pub scanlines: f32,
    pub vignette: f32,
    pub curvature: f32,
    pub flicker: f32,
    pub noise: f32,
    pub fringing: f32,
}

impl Default for Effects {
    fn default() -> Self {
        Self {
            glow: 1.0,
            scanlines: 1.0,
            vignette: 1.0,
            curvature: 1.0,
            flicker: 1.0,
            noise: 1.0,
            fringing: 1.0,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Shell {
    /// Program to run. Empty means PowerShell 7 if installed, else Windows PowerShell.
    pub program: String,
    pub args: Vec<String>,
    /// Folder to start in. Empty means wherever the app was launched from.
    pub working_directory: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Terminal {
    /// Lines of history kept for scrolling back.
    pub scrollback: usize,
}

impl Default for Terminal {
    fn default() -> Self {
        Self { scrollback: 10_000 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SoundConfig {
    /// Play a chirp when a program rings the bell.
    pub bell: bool,
    /// Play a soft click for each key typed.
    pub keys: bool,
    /// 0.0 is silent, 1.0 is full volume.
    pub volume: f32,
}

impl Default for SoundConfig {
    fn default() -> Self {
        Self { bell: true, keys: false, volume: 0.5 }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut config: Config = toml::from_str(text).map_err(|err| err.message().to_string())?;
        // Keep values in a range that cannot break layout or the shaders.
        config.font.size = config.font.size.clamp(6.0, 72.0);
        config.font.line_height = config.font.line_height.clamp(1.0, 2.5);
        config.terminal.scrollback = config.terminal.scrollback.min(1_000_000);
        let volume = config.sound.volume;
        config.sound.volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.5 };
        let e = &mut config.effects;
        for value in [
            &mut e.glow,
            &mut e.scanlines,
            &mut e.vignette,
            &mut e.curvature,
            &mut e.flicker,
            &mut e.noise,
            &mut e.fringing,
        ] {
            *value = if value.is_finite() { value.clamp(0.0, 4.0) } else { 1.0 };
        }
        Ok(config)
    }
}

/// The file written on first run, documenting every setting.
pub const TEMPLATE: &str = r#"# HACKTERM settings. Saving this file applies font and look changes at once.
# Delete a line (or the whole file) to go back to its default.

[font]
# Empty picks Cascadia Mono, then Cascadia Code, Consolas, Courier New.
family = ""
size = 11.5          # points
line_height = 1.3    # multiple of the font size

[look]
fx = "clean"         # "off", "clean" or "crt"        (Ctrl+Shift+E cycles)
phosphor = "green"   # "green", "amber", "ice", "color" (Ctrl+Shift+P cycles)
boot = true          # play the start-up readout

# Strength of each effect: 1.0 as designed, 0.0 off, 2.0 double.
# Curvature, flicker, noise and fringing only appear at fx = "crt".
[effects]
glow = 1.0
scanlines = 1.0
vignette = 1.0
curvature = 1.0
flicker = 1.0
noise = 1.0
fringing = 1.0

# Applies to tabs and panes opened after the change.
[shell]
program = ""             # empty: PowerShell 7 if installed, else Windows PowerShell
args = []
working_directory = ""   # empty: wherever the terminal was launched from

[terminal]
scrollback = 10000       # lines of history

[sound]
bell = true      # chirp when a program rings the bell
keys = false     # soft click for each key typed
volume = 0.5     # 0.0 silent to 1.0 full
"#;

/// `%APPDATA%\hackterm\config.toml` on Windows, `~/.config/hackterm/config.toml` elsewhere.
pub fn default_path() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
    };
    base.map(|dir| dir.join("hackterm").join("config.toml"))
}

/// Watches one settings file and re-reads it when it is saved.
pub struct ConfigFile {
    path: Option<PathBuf>,
    modified: Option<SystemTime>,
    pub config: Config,
    /// Why the file could not be used, if the latest read failed. The
    /// previous good settings stay in effect.
    pub error: Option<String>,
}

impl ConfigFile {
    /// Loads `path`, writing the documented template there first if nothing
    /// exists yet. With no path, defaults are used and nothing is watched.
    pub fn open(path: Option<PathBuf>) -> Self {
        if let Some(path) = &path {
            if !path.exists() {
                if let Err(err) = write_template(path) {
                    log::warn!("could not create {}: {err}", path.display());
                }
            }
        }
        let mut file = Self { path, modified: None, config: Config::default(), error: None };
        file.reload();
        file
    }

    /// Re-reads the file if it changed since the last look. Returns true when
    /// the settings or the error state changed.
    pub fn poll(&mut self) -> bool {
        let Some(path) = &self.path else { return false };
        let modified = std::fs::metadata(path).and_then(|meta| meta.modified()).ok();
        if modified == self.modified {
            return false;
        }
        self.reload()
    }

    fn reload(&mut self) -> bool {
        let Some(path) = &self.path else { return false };
        self.modified = std::fs::metadata(path).and_then(|meta| meta.modified()).ok();
        let before = (self.config.clone(), self.error.clone());
        match std::fs::read_to_string(path) {
            Ok(text) => match Config::parse(&text) {
                Ok(config) => {
                    self.config = config;
                    self.error = None;
                }
                Err(err) => {
                    log::warn!("{}: {err}", path.display());
                    self.error = Some(err);
                }
            },
            // A missing file is not an error: defaults apply.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                self.config = Config::default();
                self.error = None;
            }
            Err(err) => self.error = Some(err.to_string()),
        }
        before != (self.config.clone(), self.error.clone())
    }
}

fn write_template(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, TEMPLATE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_matches_the_defaults() {
        assert_eq!(Config::parse(TEMPLATE).unwrap(), Config::default());
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn partial_file_overrides_only_what_it_names() {
        let config = Config::parse("[look]\nphosphor = \"amber\"\n[font]\nsize = 14").unwrap();
        assert_eq!(config.look.phosphor, Phosphor::Amber);
        assert_eq!(config.look.fx, FxLevel::Clean);
        assert_eq!(config.font.size, 14.0);
        assert_eq!(config.font.line_height, 1.3);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let config = Config::parse("[font]\nsize = 500\n[effects]\nglow = -3").unwrap();
        assert_eq!(config.font.size, 72.0);
        assert_eq!(config.effects.glow, 0.0);
    }

    #[test]
    fn typos_are_reported() {
        assert!(Config::parse("[look]\nphosphor = \"purple\"").is_err());
        assert!(Config::parse("[look]\nphosphour = \"green\"").is_err());
    }
}
