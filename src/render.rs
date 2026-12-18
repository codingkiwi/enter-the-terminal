//! Draws a frame: the terminal grid and HUD are drawn sharp into an offscreen
//! texture (cell backgrounds, cursor and line art as quads, then text), and
//! the post-processing chain puts that on the window with the retro effects.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Instant;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Side;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::Term;
use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape};
use glyphon::{
    Attrs, Buffer, Cache, Color, ColorMode, Family, FontSystem, Metrics, Resolution, Shaping,
    Style, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight, Wrap,
};
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::config::{Config, Font, LookConfig};
use crate::glyphs;
use crate::help;
use crate::hud::{self, Boot, Stats};
use crate::layout::{Divider, Rect};
use crate::look::Look;
use crate::palette::{self, Rgb};
use crate::post::PostFx;
use crate::pty::{GridSize, Proxy};

const FONT_CANDIDATES: [&str; 4] = ["Cascadia Mono", "Cascadia Code", "Consolas", "Courier New"];
const TITLE_MAX_CHARS: usize = 48;
const TAB_MAX_CHARS: usize = 18;
/// Row-cache key for the start-up readout, which is not a real pane.
const BOOT_PANE: u64 = u64::MAX;
/// Row-cache key for the shortcuts screen.
const HELP_PANE: u64 = u64::MAX - 1;

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const UNDERLINE: u8 = 4;
const STRIKE: u8 = 8;
const SPACER: u8 = 16;

#[derive(Clone, PartialEq, Eq, Hash)]
struct CellSnap {
    c: char,
    zerowidth: Option<Box<[char]>>,
    fg: Rgb,
    bg: Rgb,
    flags: u8,
}

impl CellSnap {
    fn blank() -> Self {
        Self { c: ' ', zerowidth: None, fg: palette::foreground(), bg: palette::BACKGROUND, flags: 0 }
    }

    /// The character handed to the font. Line art we draw ourselves and empty
    /// cells become a space.
    fn text_char(&self) -> char {
        if self.c == '\0' || glyphs::is_builtin(self.c) { ' ' } else { self.c }
    }

    /// True when the font has nothing to draw for this cell.
    fn is_blank(&self) -> bool {
        self.text_char() == ' ' && self.zerowidth.is_none()
    }

    /// True when the font is certain to place this cell exactly on the grid.
    fn is_plain(&self) -> bool {
        self.text_char().is_ascii() && self.zerowidth.is_none()
    }
}

/// A shaped stretch of one row, drawn starting at a known column.
struct Segment {
    buffer: Buffer,
    col: usize,
}

#[derive(Default)]
struct RowCache {
    hash: u64,
    segments: Vec<Segment>,
}

/// A line of HUD text and where its top-left corner goes.
struct HudText {
    buffer: Buffer,
    left: f32,
    top: f32,
}

/// Where things go in the window, in pixels.
#[derive(Clone, Copy)]
struct Layout {
    /// Height of the title bar at the top and the status strip at the bottom.
    bar: f32,
    /// The frame around the terminal: x0, y0, x1, y1.
    frame: [f32; 4],
    /// Top-left corner of the character grid.
    origin: [f32; 2],
    /// Space available to the character grid.
    grid_area: [f32; 2],
}

impl Layout {
    fn new(width: u32, height: u32, cell_h: f32, scale: f32) -> Self {
        let (w, h) = (width as f32, height as f32);
        let inset = (6.0 * scale).round();
        let pad = (8.0 * scale).round();
        let bar = (cell_h * 1.5).round();
        Self {
            bar,
            frame: [inset, bar, w - inset, h - bar],
            origin: [inset + pad, bar + pad],
            grid_area: [w - 2.0 * (inset + pad), h - 2.0 * (bar + pad)],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    pos: [f32; 2],
    color: [f32; 4],
}

const QUAD_SHADER: &str = r#"
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs(@location(0) pos: vec2<f32>, @location(1) color: vec4<f32>) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4<f32>(pos, 0.0, 1.0);
    out.color = color;
    return out;
}

@fragment
fn fs(in: VertexOutput) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

pub struct Renderer {
    instance: wgpu::Instance,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    post: PostFx,

    font_system: FontSystem,
    swash_cache: SwashCache,
    viewport: Viewport,
    atlas: TextAtlas,
    text_renderer: TextRenderer,
    font: Font,
    family: Option<&'static str>,
    metrics: Metrics,
    cell_w: f32,
    cell_h: f32,
    scale: f32,
    layout: Layout,
    /// Shaped rows of each pane, kept between frames.
    rows: HashMap<u64, Vec<RowCache>>,
    /// Panes drawn in the current picture and where.
    drawn: Vec<(u64, Rect)>,
    /// Horizontal extent of each clickable item in the title bar.
    hits: Vec<(f32, f32, HudHit)>,

    quad_pipeline: wgpu::RenderPipeline,
    quad_buffer: wgpu::Buffer,
    quad_capacity: usize,
    quads: Vec<Vertex>,

    look: Look,
    /// The look section last applied from the settings file, to tell a real
    /// change there from an unrelated edit.
    applied_look: (LookConfig, crate::config::Effects),
    /// The settings file has a mistake in it; shown in the title bar.
    config_error: bool,
    started: Instant,
    /// The offscreen picture is out of date and must be redrawn.
    scene_dirty: bool,
    stats: Stats,
    hud_text: Vec<HudText>,
    boot: Option<Boot>,
    gpu_name: String,
    /// Whether the window has keyboard focus; the cursor is hollow when not.
    focused: bool,

    // Last so it is dropped after the surface that borrows it.
    window: Arc<Window>,
}

impl Renderer {
    pub async fn new(
        window: Arc<Window>,
        event_loop: &ActiveEventLoop,
        settings: &Config,
    ) -> anyhow::Result<Self> {
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(event_loop.owned_display_handle()),
        ));
        let surface = instance.create_surface(window.clone())?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await?;
        let (device, queue) = adapter.request_device(&wgpu::DeviceDescriptor::default()).await?;
        let gpu_name = adapter.get_info().name;

        // A non-sRGB surface blends in gamma space like other terminals do;
        // linear blending makes light-on-dark text look bold.
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);
        let post = PostFx::new(&device, format, config.width, config.height);

        // Text.
        let mut font_system = FontSystem::new();
        let swash_cache = SwashCache::new();
        let cache = Cache::new(&device);
        let viewport = Viewport::new(&device, &cache);
        let mut atlas =
            TextAtlas::with_color_mode(&device, &queue, &cache, format, ColorMode::Web);
        let text_renderer =
            TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None);

        let font = settings.font.clone();
        let family = pick_family(&font_system, &font.family);
        log::info!("font: {}", family.unwrap_or("system monospace"));

        let metrics = font_metrics(scale, &font);
        let cell_h = metrics.line_height;
        let cell_w = measure_cell_width(&mut font_system, metrics, family);

        // Quads.
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quads"),
            source: wgpu::ShaderSource::Wgsl(QUAD_SHADER.into()),
        });
        let quad_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("quads"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let quad_capacity = 6 * 4096;
        let quad_buffer = create_quad_buffer(&device, quad_capacity);

        let layout = Layout::new(config.width, config.height, cell_h, scale);
        let look = Look::from_config(settings).with_env_overrides();
        palette::set_theme(look.phosphor.theme());

        Ok(Self {
            instance,
            device,
            queue,
            surface,
            config,
            post,
            font_system,
            swash_cache,
            viewport,
            atlas,
            text_renderer,
            font,
            family,
            metrics,
            cell_w,
            cell_h,
            scale,
            layout,
            rows: HashMap::new(),
            drawn: Vec::new(),
            hits: Vec::new(),
            quad_pipeline,
            quad_buffer,
            quad_capacity,
            quads: Vec::new(),
            look,
            applied_look: (settings.look.clone(), settings.effects),
            config_error: false,
            started: Instant::now(),
            scene_dirty: true,
            stats: Stats::new(),
            hud_text: Vec::new(),
            boot: None,
            gpu_name,
            focused: true,
            window,
        })
    }

    /// The part of the window that panes share.
    pub fn content_area(&self) -> Rect {
        let ([x, y], [w, h]) = (self.layout.origin, self.layout.grid_area);
        Rect { x, y, w: w.max(1.0), h: h.max(1.0) }
    }

    /// Space left between neighbouring panes, in pixels.
    pub fn pane_gap(&self) -> f32 {
        (17.0 * self.scale).round()
    }

    /// How many cells fit in the whole window.
    pub fn grid_size(&self) -> GridSize {
        self.grid_size_for(self.content_area())
    }

    /// How many cells fit in a pane.
    pub fn grid_size_for(&self, rect: Rect) -> GridSize {
        GridSize {
            cols: ((rect.w / self.cell_w).floor() as usize).max(2),
            rows: ((rect.h / self.cell_h).floor() as usize).max(1),
            cell_w: self.cell_w.round() as u16,
            cell_h: self.cell_h as u16,
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.post.resize(&self.device, width, height);
        self.layout = Layout::new(width, height, self.cell_h, self.scale);
        self.scene_dirty = true;
    }

    /// Re-sizes text and layout after the window moves to a display with a
    /// different scale factor.
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
        self.relayout_text();
    }

    /// Applies the settings file after it was (re)read. `error` says the file
    /// could not be used and the previous settings are still in effect.
    pub fn apply_config(&mut self, config: &Config, error: bool) {
        self.config_error = error;
        if config.font != self.font {
            self.font = config.font.clone();
            self.family = pick_family(&self.font_system, &self.font.family);
            self.relayout_text();
        }
        // Only a change to the look settings resets what the hotkeys chose.
        let look = (config.look.clone(), config.effects);
        if look != self.applied_look {
            self.look = Look::from_config(config);
            palette::set_theme(self.look.phosphor.theme());
            self.applied_look = look;
        }
        self.scene_dirty = true;
    }

    /// Recomputes font metrics, cell size and layout from the current font
    /// settings and scale.
    fn relayout_text(&mut self) {
        self.metrics = font_metrics(self.scale, &self.font);
        self.cell_h = self.metrics.line_height;
        self.cell_w = measure_cell_width(&mut self.font_system, self.metrics, self.family);
        self.layout =
            Layout::new(self.config.width, self.config.height, self.cell_h, self.scale);
        self.rows.clear();
        self.scene_dirty = true;
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.scene_dirty = true;
    }

    /// Where a window position (in pixels) lands in the picture. It is
    /// passed through the same curvature as the picture, so it matches what
    /// is seen in CRT mode.
    pub fn scene_pos(&self, x: f64, y: f64) -> (f32, f32) {
        let (w, h) = (self.config.width as f32, self.config.height as f32);
        let curvature =
            self.look.shader_params(self.config.width, self.config.height, self.scale, 0.0).curvature;
        let (cx, cy) = (x as f32 / w * 2.0 - 1.0, y as f32 / h * 2.0 - 1.0);
        let factor = (1.0 + curvature * (cx * cx + cy * cy)) / (1.0 + curvature);
        ((cx * factor * 0.5 + 0.5) * w, (cy * factor * 0.5 + 0.5) * h)
    }

    /// Which cell of the pane at `rect` a picture position falls on.
    pub fn hit_in(&self, rect: Rect, x: f32, y: f32) -> Hit {
        let grid = self.grid_size_for(rect);
        let col = (x - rect.x) / self.cell_w;
        let row = (y - rect.y) / self.cell_h;
        let side = if col < 0.0 || (col < grid.cols as f32 && col.fract() < 0.5) {
            Side::Left
        } else {
            Side::Right
        };
        Hit {
            col: (col.floor().max(0.0) as usize).min(grid.cols - 1),
            row: (row.floor().max(0.0) as usize).min(grid.rows - 1),
            side,
            above: row < 0.0,
            below: row >= grid.rows as f32,
        }
    }

    /// Which clickable item of the title bar a picture position is on.
    pub fn hud_at(&self, x: f32, y: f32) -> Option<HudHit> {
        if y >= self.layout.bar {
            return None;
        }
        self.hits.iter().find(|(left, right, _)| x >= *left && x < *right).map(|(_, _, hit)| *hit)
    }

    /// Marks the terminal picture as changed so the next frame redraws it.
    pub fn invalidate(&mut self) {
        self.scene_dirty = true;
    }

    /// True while the picture changes on its own and needs regular frames.
    pub fn animating(&self) -> bool {
        self.boot.is_some() || self.look.fx.animated()
    }

    pub fn refresh_stats(&mut self) {
        self.stats.refresh();
        self.scene_dirty = true;
    }

    pub fn cycle_fx(&mut self) {
        self.look.fx = self.look.fx.next();
        self.scene_dirty = true;
    }

    pub fn cycle_phosphor(&mut self) {
        self.look.phosphor = self.look.phosphor.next();
        palette::set_theme(self.look.phosphor.theme());
        self.scene_dirty = true;
    }

    /// Plays the start-up readout. `shell` is the program now running.
    pub fn start_boot(&mut self, shell: &str) {
        let grid = self.grid_size();
        let facts = [
            ("GPU", self.gpu_name.clone()),
            (
                "DISPLAY",
                format!("{}x{} @ {}x", self.config.width, self.config.height, self.scale),
            ),
            (
                "FONT",
                format!("{} {}px", self.family.unwrap_or("monospace"), self.metrics.font_size),
            ),
            ("GRID", format!("{}x{}", grid.cols, grid.rows)),
            ("PTY", if cfg!(windows) { "ConPTY online" } else { "online" }.to_string()),
            ("SHELL", shell.to_string()),
        ];
        self.boot = Some(Boot::new(&facts));
        self.scene_dirty = true;
    }

    /// Ends the start-up readout early. Returns true if it was playing.
    pub fn skip_boot(&mut self) -> bool {
        self.scene_dirty = true;
        self.boot.take().is_some()
    }

    pub fn render(&mut self, scene: &Scene) {
        if self.boot.as_ref().is_some_and(Boot::finished) {
            self.boot = None;
            self.scene_dirty = true;
        }
        if self.boot.is_some() {
            self.scene_dirty = true;
        }
        let redraw_scene = std::mem::take(&mut self.scene_dirty);
        if redraw_scene {
            self.prepare_scene(scene);
        }

        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            other => {
                // Nothing was drawn, so the scene is still out of date.
                self.scene_dirty |= redraw_scene;
                match other {
                    wgpu::CurrentSurfaceTexture::Outdated
                    | wgpu::CurrentSurfaceTexture::Suboptimal(_) => {
                        self.surface.configure(&self.device, &self.config);
                        self.window.request_redraw();
                    }
                    wgpu::CurrentSurfaceTexture::Lost => {
                        match self.instance.create_surface(self.window.clone()) {
                            Ok(surface) => {
                                self.surface = surface;
                                self.surface.configure(&self.device, &self.config);
                                self.window.request_redraw();
                            }
                            Err(err) => log::error!("could not recreate surface: {err}"),
                        }
                    }
                    wgpu::CurrentSurfaceTexture::Validation => {
                        log::error!("surface validation error");
                    }
                    _ => {}
                }
                return;
            }
        };

        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder =
            self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let params = self.look.shader_params(
            self.config.width,
            self.config.height,
            self.scale,
            self.started.elapsed().as_secs_f32(),
        );

        if redraw_scene {
            {
                let [r, g, b, a] = palette::unit(palette::BACKGROUND);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("scene"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: self.post.scene_view(),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: r as f64,
                                g: g as f64,
                                b: b as f64,
                                a: a as f64,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });

                if !self.quads.is_empty() {
                    pass.set_pipeline(&self.quad_pipeline);
                    pass.set_vertex_buffer(0, self.quad_buffer.slice(..));
                    pass.draw(0..self.quads.len() as u32, 0..1);
                }
                if let Err(err) = self.text_renderer.render(&self.atlas, &self.viewport, &mut pass)
                {
                    log::error!("text render failed: {err}");
                }
            }
            self.post.blur(&self.queue, &mut encoder, &params);
        }
        self.post.present(&self.queue, &mut encoder, &view, &params);

        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        if redraw_scene {
            self.atlas.trim();
        }
    }

    /// Builds the quads and shaped text for the panes and HUD.
    fn prepare_scene(&mut self, scene: &Scene) {
        self.quads.clear();
        self.drawn.clear();

        let content = self.content_area();
        // The grid size shown in the status strip: the active pane's.
        let mut status = self.grid_size_for(content);
        if let Some(boot) = &self.boot {
            let (grid, cursor) = boot_grid(boot, status);
            self.prepare_pane(BOOT_PANE, content, &grid, cursor);
        } else if scene.help {
            // The shortcuts screen takes the place of the panes while open.
            let grid = help_grid(status);
            self.prepare_pane(HELP_PANE, content, &grid, None);
        } else {
            for pane in &scene.panes {
                let (grid, cursor) = snapshot(pane.term, self.focused && pane.active);
                self.prepare_pane(pane.id, pane.rect, &grid, cursor);
                if pane.active {
                    status = self.grid_size_for(pane.rect);
                    if scene.panes.len() > 1 {
                        self.push_active_marks(pane.rect);
                    }
                }
            }
            for divider in scene.dividers {
                self.push_divider(divider.rect);
            }
        }
        // Forget shaped rows of panes that are no longer on screen.
        self.rows.retain(|id, _| self.drawn.iter().any(|(drawn, _)| drawn == id));
        self.prepare_hud(scene, status.cols, status.rows);

        self.viewport.update(
            &self.queue,
            Resolution { width: self.config.width, height: self.config.height },
        );

        let window = TextBounds {
            left: 0,
            top: 0,
            right: self.config.width as i32,
            bottom: self.config.height as i32,
        };
        let (cell_w, cell_h) = (self.cell_w, self.cell_h);
        let color = rgb(palette::foreground());
        let area = move |buffer, left, top, bounds| TextArea {
            buffer,
            left,
            top,
            scale: 1.0,
            bounds,
            default_color: color,
            custom_glyphs: &[],
        };
        let rows = &self.rows;
        let grid_areas = self.drawn.iter().flat_map(|(id, rect)| {
            let rect = *rect;
            // Text is clipped to its pane so nothing spills into a neighbour.
            let bounds = TextBounds {
                left: rect.x as i32 - 2,
                top: rect.y as i32,
                right: (rect.x + rect.w).ceil() as i32 + 2,
                bottom: (rect.y + rect.h).ceil() as i32,
            };
            rows.get(id).into_iter().flatten().enumerate().flat_map(move |(row, cache)| {
                cache.segments.iter().map(move |segment| {
                    area(
                        &segment.buffer,
                        rect.x + segment.col as f32 * cell_w,
                        rect.y + row as f32 * cell_h,
                        bounds,
                    )
                })
            })
        });
        let hud_areas =
            self.hud_text.iter().map(|text| area(&text.buffer, text.left, text.top, window));
        if let Err(err) = self.text_renderer.prepare(
            &self.device,
            &self.queue,
            &mut self.font_system,
            &mut self.atlas,
            &self.viewport,
            grid_areas.chain(hud_areas),
            &mut self.swash_cache,
        ) {
            log::error!("text prepare failed: {err}");
        }

        if self.quads.len() > self.quad_capacity {
            self.quad_capacity = self.quads.len().next_power_of_two();
            self.quad_buffer = create_quad_buffer(&self.device, self.quad_capacity);
        }
        self.queue.write_buffer(&self.quad_buffer, 0, bytemuck::cast_slice(&self.quads));
    }

    /// Shapes and lays out one pane's cells with its top-left corner at `rect`.
    fn prepare_pane(
        &mut self,
        id: u64,
        rect: Rect,
        grid: &[Vec<CellSnap>],
        cursor: Option<CursorSnap>,
    ) {
        let origin = [rect.x, rect.y];
        let mut rows = self.rows.remove(&id).unwrap_or_default();
        rows.resize_with(grid.len(), RowCache::default);
        for (row, cells) in grid.iter().enumerate() {
            let mut hasher = DefaultHasher::new();
            cells.hash(&mut hasher);
            // Never zero, so a fresh cache entry always counts as stale.
            let hash = hasher.finish() | 1;
            if rows[row].hash != hash {
                rows[row].segments = self.shape_row(cells);
                rows[row].hash = hash;
            }
            self.push_row_quads(origin, row, cells);
        }
        if let Some(cursor) = cursor {
            self.push_cursor(origin, cursor);
        }
        self.rows.insert(id, rows);
        self.drawn.push((id, rect));
    }

    /// A dim line down the middle of the gap between two panes.
    fn push_divider(&mut self, gap: Rect) {
        let thin = self.scale.round().max(1.0);
        if gap.h > gap.w {
            let x = (gap.x + (gap.w - thin) / 2.0).round();
            self.push_rect(x, gap.y, x + thin, gap.y + gap.h, palette::hud_dim());
        } else {
            let y = (gap.y + (gap.h - thin) / 2.0).round();
            self.push_rect(gap.x, y, gap.x + gap.w, y + thin, palette::hud_dim());
        }
    }

    /// Bright corner brackets around the pane that has the keyboard.
    fn push_active_marks(&mut self, rect: Rect) {
        let margin = (5.0 * self.scale).round();
        let thin = self.scale.round().max(1.0);
        self.push_brackets(
            [rect.x - margin, rect.y - margin, rect.x + rect.w + margin, rect.y + rect.h + margin],
            (10.0 * self.scale).round(),
            thin * 2.0,
        );
    }

    /// Brackets on the four corners of a box, pointing inwards.
    fn push_brackets(&mut self, [x0, y0, x1, y1]: [f32; 4], arm: f32, thick: f32) {
        let corners = [(x0, y0, 1.0, 1.0), (x1, y0, -1.0, 1.0), (x0, y1, 1.0, -1.0), (x1, y1, -1.0, -1.0)];
        for (cx, cy, dx, dy) in corners {
            let (xa, xb) = (cx.min(cx + dx * arm), cx.max(cx + dx * arm));
            let (ya, yb) = (cy.min(cy + dy * arm), cy.max(cy + dy * arm));
            let (xt, yt) = (cx.min(cx + dx * thick), cy.min(cy + dy * thick));
            self.push_rect(xa, yt, xb, yt + thick, palette::hud_bright());
            self.push_rect(xt, ya, xt + thick, yb, palette::hud_bright());
        }
    }

    /// The frame around the panes, the title bar (with tabs) and the status strip.
    fn prepare_hud(&mut self, scene: &Scene, cols: usize, rows: usize) {
        let [x0, y0, x1, y1] = self.layout.frame;
        let thin = self.scale.round().max(1.0);

        self.push_rect(x0, y0, x1, y0 + thin, palette::hud_dim());
        self.push_rect(x0, y1 - thin, x1, y1, palette::hud_dim());
        self.push_rect(x0, y0, x0 + thin, y1, palette::hud_dim());
        self.push_rect(x1 - thin, y0, x1, y1, palette::hud_dim());
        self.push_brackets([x0, y0, x1, y1], (14.0 * self.scale).round(), thin * 2.0);

        let top_left = vec![
            ("HACKTERM".to_string(), palette::hud_bright(), true),
            hud::span(" // ", palette::hud_dim()),
        ];
        // The right of the title bar, from the edge inwards. All but the
        // error notice are buttons.
        let mut top_right = vec![
            (
                vec![
                    hud::span("PHOSPHOR ", palette::hud_dim()),
                    hud::span(self.look.phosphor.label(), palette::hud_bright()),
                ],
                Some(HudHit::Phosphor),
            ),
            (
                vec![
                    hud::span("FX ", palette::hud_dim()),
                    hud::span(self.look.fx.label(), palette::hud_bright()),
                ],
                Some(HudHit::Fx),
            ),
            (
                vec![
                    hud::span("? ", palette::hud_bright()),
                    hud::span("KEYS", palette::hud_dim()),
                ],
                Some(HudHit::Help),
            ),
        ];
        if self.config_error {
            top_right.push((vec![("CONFIG ERROR".to_string(), hud::WARN, true)], None));
        }
        // An open prompt (search, rename) takes over the left of the status strip.
        let bottom_left = match &scene.prompt {
            Some(prompt) => {
                let mut spans = vec![
                    hud::span(prompt.label, palette::hud_dim()),
                    (format!("{}\u{2588}", prompt.text), palette::hud_bright(), true),
                ];
                if let Some(warning) = prompt.warning {
                    spans.push((format!("   {warning}"), hud::WARN, true));
                }
                spans.push(hud::span(format!("   {}", prompt.hint), palette::hud_dim()));
                spans
            }
            None => self.stats.spans(),
        };
        let bottom_right = vec![
            hud::span(format!("{cols}x{rows}"), palette::hud_bright()),
            hud::span("   ", palette::hud_dim()),
            hud::span(hud::clock(), palette::hud_bright()),
        ];

        let left = self.layout.origin[0];
        let right = self.config.width as f32 - left;
        let top = ((self.layout.bar - self.cell_h) / 2.0).round();
        let bottom = self.config.height as f32 - self.layout.bar + top;

        self.hud_text.clear();
        self.hits.clear();
        let mut x = left + self.push_hud(top_left, left, false, top);
        let mut edge = right;
        for (spans, hit) in top_right {
            let width = self.push_hud(spans, edge, true, top);
            if let Some(hit) = hit {
                self.hits.push((edge - width, edge, hit));
            }
            edge -= width + (self.cell_w * 3.0).round();
        }
        self.push_hud(bottom_left, left, false, bottom);
        self.push_hud(bottom_right, right, true, bottom);

        // One tab shows its title in full; several show a label each.
        if scene.tabs.len() > 1 {
            let pad = (2.0 * self.scale).round();
            for (index, (title, active)) in scene.tabs.iter().enumerate() {
                let label = format!(" {} {} ", index + 1, shorten(title, TAB_MAX_CHARS));
                // The current tab is drawn inverted.
                let span = if *active {
                    (label, palette::BACKGROUND, true)
                } else {
                    (label, palette::foreground(), false)
                };
                let start = x.round();
                let width = self.push_hud(vec![span], start, false, top);
                if *active {
                    let (y0, y1) = (top - pad, top + self.cell_h + pad);
                    self.push_rect(start, y0, start + width, y1, palette::hud_bright());
                }
                self.hits.push((start, start + width, HudHit::Tab(index)));
                x = start + width + (self.cell_w * 0.5).round();
            }
        } else {
            let title = scene.tabs.first().map_or("", |(title, _)| title.as_str());
            let span = hud::span(shorten(title, TITLE_MAX_CHARS), palette::foreground());
            let start = x.round();
            let width = self.push_hud(vec![span], start, false, top);
            self.hits.push((start, start + width, HudHit::Tab(0)));
        }
    }

    /// Adds a line of HUD text starting (or, right-aligned, ending) at
    /// `anchor`. Returns its width.
    fn push_hud(&mut self, spans: Vec<hud::Span>, anchor: f32, right_aligned: bool, top: f32) -> f32 {
        let spans: Vec<_> =
            spans.into_iter().map(|(text, color, bold)| (text, color, bold as u8 * BOLD)).collect();
        let buffer = self.shape_spans(&spans);
        let width = buffer.layout_runs().next().map_or(0.0, |run| run.line_w);
        let left = if right_aligned { (anchor - width).round() } else { anchor.round() };
        self.hud_text.push(HudText { buffer, left, top });
        width
    }

    /// Shapes one row. The whole row is shaped as a single run when every glyph
    /// lands on its cell; otherwise (a fallback font with different advances)
    /// the row is split so each odd character is pinned to its own column.
    fn shape_row(&mut self, cells: &[CellSnap]) -> Vec<Segment> {
        let end = cells.iter().rposition(|cell| !cell.is_blank()).map_or(0, |i| i + 1);
        let cells = &cells[..end];
        if cells.is_empty() {
            return Vec::new();
        }

        let whole = self.shape_cells(cells, 0);
        if self.is_aligned(&whole, cells) {
            return vec![whole];
        }

        let mut segments = Vec::new();
        let mut start = 0;
        for (i, cell) in cells.iter().enumerate() {
            if cell.flags & SPACER != 0 || cell.is_plain() {
                continue;
            }
            if start < i {
                segments.push(self.shape_cells(&cells[start..i], start));
            }
            segments.push(self.shape_cells(&cells[i..i + 1], i));
            start = i + 1;
        }
        if start < cells.len() {
            segments.push(self.shape_cells(&cells[start..], start));
        }
        segments
    }

    fn shape_cells(&mut self, cells: &[CellSnap], col: usize) -> Segment {
        // Group consecutive cells that share a style into spans.
        let mut spans: Vec<(String, Rgb, u8)> = Vec::new();
        for cell in cells {
            if cell.flags & SPACER != 0 {
                continue;
            }
            let style = cell.flags & (BOLD | ITALIC);
            if spans.last().is_none_or(|(_, fg, flags)| *fg != cell.fg || *flags != style) {
                spans.push((String::new(), cell.fg, style));
            }
            let text = &mut spans.last_mut().unwrap().0;
            text.push(cell.text_char());
            if let Some(extra) = &cell.zerowidth {
                text.extend(extra.iter());
            }
        }
        Segment { buffer: self.shape_spans(&spans), col }
    }

    /// Lays out one line of styled text in the terminal font.
    fn shape_spans(&mut self, spans: &[(String, Rgb, u8)]) -> Buffer {
        let base = match self.family {
            Some(name) => Attrs::new().family(Family::Name(name)),
            None => Attrs::new().family(Family::Monospace),
        };
        let mut buffer = Buffer::new_empty(self.metrics);
        buffer.set_wrap(Wrap::None);
        buffer.set_size(None, Some(self.cell_h));
        buffer.set_rich_text(
            spans.iter().map(|(text, fg, flags)| {
                let mut attrs = base.clone().color(rgb(*fg));
                if flags & BOLD != 0 {
                    attrs = attrs.weight(Weight::BOLD);
                }
                if flags & ITALIC != 0 {
                    attrs = attrs.style(Style::Italic);
                }
                (text.as_str(), attrs)
            }),
            &base,
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut self.font_system, false);
        buffer
    }

    /// True when every glyph of a whole-row segment starts on its cell boundary.
    fn is_aligned(&self, segment: &Segment, cells: &[CellSnap]) -> bool {
        if cells.iter().all(CellSnap::is_plain) {
            return true;
        }

        // Byte offset in the shaped text -> column.
        let mut starts = Vec::with_capacity(cells.len());
        let mut offset = 0;
        for (col, cell) in cells.iter().enumerate() {
            if cell.flags & SPACER != 0 {
                continue;
            }
            starts.push((offset, col));
            offset += cell.text_char().len_utf8();
            if let Some(extra) = &cell.zerowidth {
                offset += extra.iter().map(|c| c.len_utf8()).sum::<usize>();
            }
        }

        segment.buffer.layout_runs().all(|run| {
            run.glyphs.iter().all(|glyph| {
                match starts.binary_search_by_key(&glyph.start, |(offset, _)| *offset) {
                    Ok(i) => (glyph.x - starts[i].1 as f32 * self.cell_w).abs() < 0.75,
                    // Combining marks sit inside a cell; they do not move the grid.
                    Err(_) => true,
                }
            })
        })
    }

    fn push_row_quads(&mut self, origin: [f32; 2], row: usize, cells: &[CellSnap]) {
        let cell_w = self.cell_w;
        let col_x = move |col: usize| (origin[0] + col as f32 * cell_w).round();
        let top = origin[1] + row as f32 * self.cell_h;
        let bottom = top + self.cell_h;
        let thickness = (self.metrics.font_size / 14.0).round().max(1.0);

        // Backgrounds, merged across neighbouring cells of the same colour.
        let mut col = 0;
        while col < cells.len() {
            let bg = cells[col].bg;
            let mut end = col + 1;
            while end < cells.len() && cells[end].bg == bg {
                end += 1;
            }
            if bg != palette::BACKGROUND {
                self.push_rect(col_x(col), top, col_x(end), bottom, bg);
            }
            col = end;
        }

        let mut rects = Vec::new();
        for (col, cell) in cells.iter().enumerate() {
            let (left, right) = (col_x(col), col_x(col + 1));
            if glyphs::is_builtin(cell.c) {
                rects.clear();
                glyphs::draw(cell.c, [left, top, right, bottom], thickness, |x0, y0, x1, y1, a| {
                    rects.push((x0, y0, x1, y1, a))
                });
                for &(x0, y0, x1, y1, coverage) in &rects {
                    self.push_rect(x0, y0, x1, y1, blend(cell.bg, cell.fg, coverage));
                }
            }
            if cell.flags & UNDERLINE != 0 {
                let y = bottom - 2.0 * thickness;
                self.push_rect(left, y, right, y + thickness, cell.fg);
            }
            if cell.flags & STRIKE != 0 {
                let y = (top + self.cell_h * 0.55).round();
                self.push_rect(left, y, right, y + thickness, cell.fg);
            }
        }
    }

    fn push_cursor(&mut self, origin: [f32; 2], cursor: CursorSnap) {
        // Whole pixels, so the cursor shares edges with its neighbours.
        let cell_w = self.cell_w;
        let col_x = move |col: usize| (origin[0] + col as f32 * cell_w).round();
        let left = col_x(cursor.col);
        let right = col_x(cursor.col + cursor.width);
        let top = origin[1] + cursor.row as f32 * self.cell_h;
        let bottom = top + self.cell_h;
        let t = (self.metrics.font_size / 8.0).round().max(1.0);
        let color = palette::cursor();
        match cursor.shape {
            CursorShape::Block => self.push_rect(left, top, right, bottom, color),
            CursorShape::Underline => self.push_rect(left, bottom - t, right, bottom, color),
            CursorShape::Beam => self.push_rect(left, top, left + t, bottom, color),
            CursorShape::HollowBlock => {
                self.push_rect(left, top, right, top + t, color);
                self.push_rect(left, bottom - t, right, bottom, color);
                self.push_rect(left, top, left + t, bottom, color);
                self.push_rect(right - t, top, right, bottom, color);
            }
            CursorShape::Hidden => {}
        }
    }

    fn push_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Rgb) {
        let (w, h) = (self.config.width as f32, self.config.height as f32);
        let ndc = |x: f32, y: f32| [x / w * 2.0 - 1.0, 1.0 - y / h * 2.0];
        let color = palette::unit(color);
        let corners = [ndc(x0, y0), ndc(x1, y0), ndc(x0, y1), ndc(x1, y1)];
        for i in [0, 1, 2, 2, 1, 3] {
            self.quads.push(Vertex { pos: corners[i], color });
        }
    }
}

/// One pane to draw.
pub struct PaneView<'a> {
    pub id: u64,
    pub rect: Rect,
    pub term: &'a FairMutex<Term<Proxy>>,
    /// This pane has the keyboard.
    pub active: bool,
}

/// Everything in the current tab, plus the tab labels.
pub struct Scene<'a> {
    pub panes: Vec<PaneView<'a>>,
    /// The gaps between panes.
    pub dividers: &'a [Divider],
    /// Title of each tab and whether it is the current one.
    pub tabs: Vec<(String, bool)>,
    /// A line being typed into the status strip (search, rename).
    pub prompt: Option<Prompt>,
    /// Show the shortcuts screen instead of the panes.
    pub help: bool,
}

/// Text being typed into the status strip.
pub struct Prompt {
    pub label: &'static str,
    pub text: String,
    pub warning: Option<&'static str>,
    pub hint: &'static str,
}

/// Something clickable in the title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudHit {
    Tab(usize),
    Fx,
    Phosphor,
    Help,
}

/// The end of `text` that fits in `max` characters, marked when cut.
fn shorten(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    std::iter::once('\u{2026}').chain(chars[chars.len() - max + 1..].iter().copied()).collect()
}

/// The cell under a position, clamped to the pane's grid.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub col: usize,
    pub row: usize,
    /// Which half of the cell the position is in.
    pub side: Side,
    /// The position is above the first row or below the last.
    pub above: bool,
    pub below: bool,
}

struct CursorSnap {
    row: usize,
    col: usize,
    width: usize,
    shape: CursorShape,
}

/// Copies what is on screen out of the terminal so the lock is held briefly.
fn snapshot<T: EventListener>(
    term: &FairMutex<Term<T>>,
    focused: bool,
) -> (Vec<Vec<CellSnap>>, Option<CursorSnap>) {
    let term = term.lock();
    let (cols, rows) = (term.columns(), term.screen_lines());
    let content = term.renderable_content();
    let offset = content.display_offset as i32;

    let mut grid = vec![vec![CellSnap::blank(); cols]; rows];
    for indexed in content.display_iter {
        let row = indexed.point.line.0 + offset;
        let col = indexed.point.column.0;
        if row < 0 || row as usize >= rows || col >= cols {
            continue;
        }
        let cell = indexed.cell;

        let mut fg = resolve(cell.fg, content.colors);
        let mut bg = resolve(cell.bg, content.colors);
        if cell.flags.contains(Flags::DIM) {
            fg = palette::dim(fg);
        }
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if cell.flags.contains(Flags::HIDDEN) {
            fg = bg;
        }
        if content.selection.is_some_and(|range| range.contains(indexed.point)) {
            fg = palette::BACKGROUND;
            bg = palette::foreground();
        }

        let mut flags = 0;
        if cell.flags.contains(Flags::BOLD) {
            flags |= BOLD;
        }
        if cell.flags.contains(Flags::ITALIC) {
            flags |= ITALIC;
        }
        if cell.flags.intersects(Flags::ALL_UNDERLINES) {
            flags |= UNDERLINE;
        }
        if cell.flags.contains(Flags::STRIKEOUT) {
            flags |= STRIKE;
        }
        if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            flags |= SPACER;
        }

        grid[row as usize][col] =
            CellSnap { c: cell.c, zerowidth: cell.zerowidth().map(Into::into), fg, bg, flags };
    }

    let point = content.cursor.point;
    let row = point.line.0 + offset;
    let col = point.column.0;
    let visible = content.cursor.shape != CursorShape::Hidden
        && row >= 0
        && (row as usize) < rows
        && col < cols;
    let cursor = visible.then(|| {
        let row = row as usize;
        let wide = grid[row].get(col + 1).is_some_and(|next| next.flags & SPACER != 0);
        let shape = match content.cursor.shape {
            CursorShape::Block if !focused => CursorShape::HollowBlock,
            shape => shape,
        };
        if shape == CursorShape::Block {
            // The block covers the cell, so draw its character in the background colour.
            grid[row][col].fg = palette::BACKGROUND;
        }
        CursorSnap { row, col, width: if wide { 2 } else { 1 }, shape }
    });

    (grid, cursor)
}

/// The keyboard shortcuts laid out as terminal cells: two columns of
/// sections when there is room, one otherwise.
fn help_grid(size: GridSize) -> Vec<Vec<CellSnap>> {
    let mut grid = vec![vec![CellSnap::blank(); size.cols]; size.rows];
    let mut put = |row: usize, col: usize, text: &str, fg: Rgb, bold: bool| {
        for (i, c) in text.chars().enumerate() {
            if let Some(cell) = grid.get_mut(row).and_then(|cells| cells.get_mut(col + i)) {
                *cell = CellSnap {
                    c,
                    zerowidth: None,
                    fg,
                    bg: palette::BACKGROUND,
                    flags: bold as u8 * BOLD,
                };
            }
        }
    };

    put(1, 2, "KEYBOARD SHORTCUTS", palette::hud_bright(), true);
    // A column holds the indent, the keys, the description and a gap.
    let width = 2 + help::KEY_WIDTH + help::ACTION_WIDTH + 2;
    let columns = if size.cols >= 2 + 2 * width { 2 } else { 1 };
    let per_column = help::SECTIONS.len().div_ceil(columns);
    for (index, sections) in help::SECTIONS.chunks(per_column).enumerate() {
        let col = 2 + index * width;
        let mut row = 3;
        for (name, shortcuts) in sections {
            put(row, col, name, palette::hud_dim(), true);
            row += 1;
            for (keys, action) in *shortcuts {
                put(row, col + 2, keys, palette::hud_bright(), false);
                put(row, col + 2 + help::KEY_WIDTH, action, palette::foreground(), false);
                row += 1;
            }
            row += 1;
        }
    }
    put(size.rows.saturating_sub(2), 2, "Press any key or click to close", palette::hud_dim(), false);
    grid
}

/// The start-up readout laid out as terminal cells, with a cursor after the
/// last typed character.
fn boot_grid(boot: &Boot, size: GridSize) -> (Vec<Vec<CellSnap>>, Option<CursorSnap>) {
    let mut grid = vec![vec![CellSnap::blank(); size.cols]; size.rows];
    let mut cursor = None;
    for (row, line) in boot.visible().into_iter().take(size.rows).enumerate() {
        for (col, (c, fg, bold)) in line.iter().take(size.cols).enumerate() {
            grid[row][col] = CellSnap {
                c: *c,
                zerowidth: None,
                fg: *fg,
                bg: palette::BACKGROUND,
                flags: *bold as u8 * BOLD,
            };
        }
        if line.len() < size.cols {
            cursor = Some(CursorSnap { row, col: line.len(), width: 1, shape: CursorShape::Block });
        }
    }
    (grid, cursor)
}

fn resolve(color: AnsiColor, colors: &Colors) -> Rgb {
    let lookup = |index: usize| match colors[index] {
        Some(c) => [c.r, c.g, c.b],
        None => palette::default_color(index),
    };
    match color {
        AnsiColor::Named(name) => lookup(name as usize),
        AnsiColor::Indexed(index) => lookup(index as usize),
        AnsiColor::Spec(c) => [c.r, c.g, c.b],
    }
}

fn rgb(c: Rgb) -> Color {
    Color::rgb(c[0], c[1], c[2])
}

/// `amount` of the way from `from` to `to`.
fn blend(from: Rgb, to: Rgb, amount: f32) -> Rgb {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount).round() as u8;
    [mix(from[0], to[0]), mix(from[1], to[1]), mix(from[2], to[2])]
}

fn create_quad_buffer(device: &wgpu::Device, vertices: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("quads"),
        size: (vertices * std::mem::size_of::<Vertex>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Font size and line height in pixels for a display scale factor.
fn font_metrics(scale: f32, font: &Font) -> Metrics {
    let font_px = (font.size * 96.0 / 72.0 * scale).round().max(1.0);
    Metrics::new(font_px, (font_px * font.line_height).round().max(1.0))
}

/// The font family to use: the one asked for if it is installed, otherwise
/// the first installed of the built-in list.
fn pick_family(font_system: &FontSystem, wanted: &str) -> Option<&'static str> {
    let installed = |family: &str| {
        font_system
            .db()
            .faces()
            .any(|face| face.families.iter().any(|(name, _)| name.eq_ignore_ascii_case(family)))
    };
    if !wanted.is_empty() {
        if installed(wanted) {
            // Kept for the life of the program; settings change rarely.
            return Some(Box::leak(wanted.to_string().into_boxed_str()));
        }
        log::warn!("font `{wanted}` is not installed; using a default");
    }
    FONT_CANDIDATES.iter().copied().find(|candidate| installed(candidate))
}

/// Advance of one character in the chosen font, in pixels.
fn measure_cell_width(
    font_system: &mut FontSystem,
    metrics: Metrics,
    family: Option<&'static str>,
) -> f32 {
    let attrs = match family {
        Some(name) => Attrs::new().family(Family::Name(name)),
        None => Attrs::new().family(Family::Monospace),
    };
    let sample = "MMMMMMMMMMMMMMMMMMMM";
    let mut buffer = Buffer::new_empty(metrics);
    buffer.set_wrap(Wrap::None);
    buffer.set_text(sample, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(font_system, false);
    buffer
        .layout_runs()
        .next()
        .map(|run| run.line_w / sample.len() as f32)
        .filter(|w| *w > 0.0)
        .unwrap_or(metrics.font_size * 0.6)
}
