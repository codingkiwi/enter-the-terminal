//! The bell and the optional key click. Both are synthesised, so there are
//! no sound files, and the audio device is only opened when first needed.

use std::num::NonZero;
use std::time::{Duration, Instant};

use rodio::buffer::SamplesBuffer;
use rodio::{DeviceSinkBuilder, MixerDeviceSink};

use crate::config::SoundConfig;

const RATE: u32 = 44_100;
/// Bells closer together than this are played as one.
const BELL_GAP: Duration = Duration::from_millis(120);

pub struct Sound {
    settings: SoundConfig,
    device: Option<MixerDeviceSink>,
    /// Opening the audio device failed; do not keep trying.
    unavailable: bool,
    click: Vec<f32>,
    bell: Vec<f32>,
    last_bell: Option<Instant>,
}

impl Sound {
    pub fn new(settings: SoundConfig) -> Self {
        Self {
            settings,
            device: None,
            unavailable: false,
            click: click(),
            bell: bell(),
            last_bell: None,
        }
    }

    pub fn configure(&mut self, settings: SoundConfig) {
        self.settings = settings;
    }

    /// A key was typed.
    pub fn key(&mut self) {
        if self.settings.keys {
            self.play(false);
        }
    }

    /// A program rang the bell.
    pub fn bell(&mut self) {
        let now = Instant::now();
        if !self.settings.bell || self.last_bell.is_some_and(|at| now - at < BELL_GAP) {
            return;
        }
        self.last_bell = Some(now);
        self.play(true);
    }

    fn play(&mut self, bell: bool) {
        let volume = self.settings.volume;
        if volume <= 0.0 || self.unavailable {
            return;
        }
        if self.device.is_none() {
            match DeviceSinkBuilder::open_default_sink() {
                Ok(mut device) => {
                    device.log_on_drop(false);
                    self.device = Some(device);
                }
                Err(err) => {
                    log::warn!("no sound: {err}");
                    self.unavailable = true;
                    return;
                }
            }
        }
        let Some(device) = &self.device else { return };
        let samples = if bell { &self.bell } else { &self.click };
        let samples: Vec<f32> = samples.iter().map(|sample| sample * volume).collect();
        let (mono, rate) = (NonZero::new(1).unwrap(), NonZero::new(RATE).unwrap());
        device.mixer().add(SamplesBuffer::new(mono, rate, samples));
    }
}

fn seconds(index: usize) -> f32 {
    index as f32 / RATE as f32
}

/// A short, soft tick: a burst of noise over a low thump, fading fast.
fn click() -> Vec<f32> {
    let mut noise: u32 = 0x2545_f491;
    (0..RATE as usize * 28 / 1000)
        .map(|index| {
            let t = seconds(index);
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let hiss = (noise >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0;
            let thump = (t * 1400.0 * std::f32::consts::TAU).sin();
            (hiss * 0.35 + thump * 0.45) * (-t * 260.0).exp() * 0.5
        })
        .collect()
}

/// A two-note chirp with a quick attack and a short tail.
fn bell() -> Vec<f32> {
    (0..RATE as usize * 220 / 1000)
        .map(|index| {
            let t = seconds(index);
            let tone = (t * 880.0 * std::f32::consts::TAU).sin()
                + 0.5 * (t * 1320.0 * std::f32::consts::TAU).sin();
            let attack = (t / 0.004).min(1.0);
            tone * attack * (-t * 16.0).exp() * 0.4
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_short_and_within_range() {
        for (samples, max_ms) in [(click(), 40), (bell(), 300)] {
            assert!(!samples.is_empty());
            assert!(samples.len() <= RATE as usize * max_ms / 1000);
            assert!(samples.iter().all(|sample| sample.abs() <= 1.0));
            // Ends near silence, so there is no pop when it stops.
            assert!(samples.last().unwrap().abs() < 0.02);
        }
    }

    /// Needs a sound device, so it only runs when asked for
    /// (`cargo test -- --ignored`). Plays at a barely audible volume.
    #[test]
    #[ignore]
    fn opens_the_default_device_and_plays() {
        let mut sound = Sound::new(SoundConfig { bell: true, keys: true, volume: 0.01 });
        sound.bell();
        sound.key();
        assert!(sound.device.is_some() && !sound.unavailable);
        std::thread::sleep(Duration::from_millis(300));
    }
}
