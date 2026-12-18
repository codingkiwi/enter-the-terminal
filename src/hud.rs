//! Live system readings for the status strip, and the boot sequence text.

use std::time::Instant;

use sysinfo::{Networks, System};

use crate::palette::{self, Rgb};

pub const WARN: Rgb = [0xe6, 0xd3, 0x4a];

/// A piece of text with one colour.
pub type Span = (String, Rgb, bool);

pub fn span(text: impl Into<String>, color: Rgb) -> Span {
    (text.into(), color, false)
}

pub struct Stats {
    system: Option<System>,
    networks: Option<Networks>,
    last: Instant,
    primed: bool,
    cpu: f32,
    mem_used: u64,
    mem_total: u64,
    /// Bytes per second.
    down: f64,
    up: f64,
}

impl Stats {
    pub fn new() -> Self {
        let mut stats = Self {
            system: System::new().ok(),
            networks: Networks::new_with_refreshed_list().ok(),
            last: Instant::now(),
            primed: false,
            cpu: 0.0,
            mem_used: 0,
            mem_total: 0,
            down: 0.0,
            up: 0.0,
        };
        stats.refresh();
        stats
    }

    pub fn refresh(&mut self) {
        let elapsed = self.last.elapsed().as_secs_f64().max(0.001);
        self.last = Instant::now();

        if let Some(system) = &mut self.system {
            system.refresh_cpu_usage();
            system.refresh_memory();
            // The first reading has nothing to compare against and is meaningless.
            if self.primed {
                self.cpu = system.global_cpu_usage();
            }
            self.primed = true;
            self.mem_used = system.used_memory();
            self.mem_total = system.total_memory();
        }
        if let Some(networks) = &mut self.networks {
            networks.refresh(true);
            let (mut received, mut sent) = (0u64, 0u64);
            for (_, data) in networks.iter() {
                received += data.received();
                sent += data.transmitted();
            }
            self.down = received as f64 / elapsed;
            self.up = sent as f64 / elapsed;
        }
    }

    /// "CPU [||||......] 37%  MEM 8.1/31.9G  NET v 12K ^ 3K"
    pub fn spans(&self) -> Vec<Span> {
        const SLOTS: usize = 10;
        let filled = ((self.cpu / 100.0 * SLOTS as f32).round() as usize).min(SLOTS);
        let cpu_color = if self.cpu >= 85.0 { WARN } else { palette::hud_bright() };
        let gib = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
        vec![
            span("CPU [", palette::hud_dim()),
            span("|".repeat(filled), cpu_color),
            span(".".repeat(SLOTS - filled), palette::hud_dim()),
            span("] ", palette::hud_dim()),
            span(format!("{:>3.0}%", self.cpu), cpu_color),
            span("   MEM ", palette::hud_dim()),
            span(format!("{:.1}/{:.1}G", gib(self.mem_used), gib(self.mem_total)), palette::hud_bright()),
            span("   NET \u{2193}", palette::hud_dim()),
            span(rate(self.down), palette::hud_bright()),
            span(" \u{2191}", palette::hud_dim()),
            span(rate(self.up), palette::hud_bright()),
        ]
    }
}

fn rate(bytes_per_second: f64) -> String {
    if bytes_per_second >= 1_048_576.0 {
        format!("{:>4.1}M", bytes_per_second / 1_048_576.0)
    } else {
        format!("{:>4.0}K", bytes_per_second / 1024.0)
    }
}

pub fn clock() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// The start-up readout: real facts about this session, typed out quickly.
pub struct Boot {
    start: Instant,
    lines: Vec<Vec<Span>>,
    total_chars: usize,
}

const CHARS_PER_SECOND: f32 = 420.0;
const HOLD_SECONDS: f32 = 0.55;

impl Boot {
    pub fn new(facts: &[(&str, String)]) -> Self {
        let mut lines = vec![
            vec![(format!("HACKTERM v{}", env!("CARGO_PKG_VERSION")), palette::hud_bright(), true)],
            vec![span("NATIVE TERMINAL CORE // INITIALISING", palette::hud_dim())],
            Vec::new(),
        ];
        for (label, value) in facts {
            let dots = ".".repeat(12usize.saturating_sub(label.len()));
            lines.push(vec![
                span(format!("> {label} {dots} "), palette::hud_dim()),
                span(value.to_uppercase(), palette::hud_bright()),
            ]);
        }
        lines.push(Vec::new());
        lines.push(vec![("LINK ESTABLISHED".to_string(), palette::hud_bright(), true)]);

        let total_chars =
            lines.iter().flatten().map(|(text, _, _)| text.chars().count()).sum::<usize>();
        Self { start: Instant::now(), lines, total_chars }
    }

    pub fn finished(&self) -> bool {
        self.start.elapsed().as_secs_f32() > self.total_chars as f32 / CHARS_PER_SECOND + HOLD_SECONDS
    }

    /// The lines as typed so far: each visible character with its colour.
    pub fn visible(&self) -> Vec<Vec<(char, Rgb, bool)>> {
        let mut budget = (self.start.elapsed().as_secs_f32() * CHARS_PER_SECOND) as usize;
        let mut out = Vec::new();
        for line in &self.lines {
            let mut row = Vec::new();
            for (text, color, bold) in line {
                for c in text.chars() {
                    if budget == 0 {
                        out.push(row);
                        return out;
                    }
                    budget -= 1;
                    row.push((c, *color, *bold));
                }
            }
            out.push(row);
        }
        out
    }
}
