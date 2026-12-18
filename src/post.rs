//! The post-processing chain. The terminal is drawn sharp into `scene`; a
//! blurred half-size copy provides the glow, and a final pass combines them
//! onto the window with tint, scanlines and the other CRT effects.

use crate::look::ShaderParams;

/// (source, destination) texture and blur step for each pass. 0 is the scene,
/// 1 and 2 the two half-size glow textures. The second pair widens the glow.
const BLUR_PASSES: [(usize, usize, [f32; 2]); 4] =
    [(0, 1, [1.0, 0.0]), (1, 2, [0.0, 1.0]), (2, 1, [2.5, 0.0]), (1, 2, [0.0, 2.5])];

pub struct PostFx {
    format: wgpu::TextureFormat,
    sampler: wgpu::Sampler,
    blur_pipeline: wgpu::RenderPipeline,
    final_pipeline: wgpu::RenderPipeline,
    params_buffer: wgpu::Buffer,
    blur_buffers: Vec<wgpu::Buffer>,

    // Rebuilt on resize. Views: scene, glow A, glow B.
    views: [wgpu::TextureView; 3],
    blur_binds: Vec<wgpu::BindGroup>,
    final_bind: wgpu::BindGroup,
}

impl PostFx {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, width: u32, height: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post"),
            source: wgpu::ShaderSource::Wgsl(include_str!("post.wgsl").into()),
        });
        let pipeline = |label: &str, fragment: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let blur_pipeline = pipeline("blur", "fs_blur");
        let final_pipeline = pipeline("final", "fs_final");

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("post"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform = |size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("post uniform"),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let params_buffer = uniform(std::mem::size_of::<ShaderParams>());
        let blur_buffers: Vec<_> = BLUR_PASSES.iter().map(|_| uniform(16)).collect();

        let (views, blur_binds, final_bind) = build_targets(
            device,
            format,
            width,
            height,
            &sampler,
            &blur_pipeline,
            &final_pipeline,
            &params_buffer,
            &blur_buffers,
        );

        Self {
            format,
            sampler,
            blur_pipeline,
            final_pipeline,
            params_buffer,
            blur_buffers,
            views,
            blur_binds,
            final_bind,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        (self.views, self.blur_binds, self.final_bind) = build_targets(
            device,
            self.format,
            width,
            height,
            &self.sampler,
            &self.blur_pipeline,
            &self.final_pipeline,
            &self.params_buffer,
            &self.blur_buffers,
        );
    }

    /// The texture the terminal itself is drawn into.
    pub fn scene_view(&self) -> &wgpu::TextureView {
        &self.views[0]
    }

    /// Blurs the scene into the glow texture. Needed only when the scene changed.
    pub fn blur(&self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, params: &ShaderParams) {
        // Glow textures are half size, so one of their texels is 2 / resolution.
        let texel = [2.0 / params.resolution[0], 2.0 / params.resolution[1]];
        for (i, (_, destination, step)) in BLUR_PASSES.iter().enumerate() {
            let data = [step[0] * texel[0], step[1] * texel[1], 0.0, 0.0];
            queue.write_buffer(&self.blur_buffers[i], 0, bytemuck::cast_slice(&data));
            let mut pass = begin_pass(encoder, &self.views[*destination]);
            pass.set_pipeline(&self.blur_pipeline);
            pass.set_bind_group(0, &self.blur_binds[i], &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// Draws the finished picture onto `target`.
    pub fn present(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        params: &ShaderParams,
    ) {
        queue.write_buffer(&self.params_buffer, 0, bytemuck::bytes_of(params));
        let mut pass = begin_pass(encoder, target);
        pass.set_pipeline(&self.final_pipeline);
        pass.set_bind_group(0, &self.final_bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

pub fn begin_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_targets(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    sampler: &wgpu::Sampler,
    blur_pipeline: &wgpu::RenderPipeline,
    final_pipeline: &wgpu::RenderPipeline,
    params_buffer: &wgpu::Buffer,
    blur_buffers: &[wgpu::Buffer],
) -> ([wgpu::TextureView; 3], Vec<wgpu::BindGroup>, wgpu::BindGroup) {
    let target = |label: &str, width: u32, height: u32| {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: width.max(1),
                    height: height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    };
    let views = [
        target("scene", width, height),
        target("glow a", width / 2, height / 2),
        target("glow b", width / 2, height / 2),
    ];

    let blur_layout = blur_pipeline.get_bind_group_layout(0);
    let blur_binds = BLUR_PASSES
        .iter()
        .enumerate()
        .map(|(i, (source, _, _))| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("blur"),
                layout: &blur_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&views[*source]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: blur_buffers[i].as_entire_binding(),
                    },
                ],
            })
        })
        .collect();

    let final_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("final"),
        layout: &final_pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&views[0]),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&views[2]),
            },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(sampler) },
            wgpu::BindGroupEntry { binding: 3, resource: params_buffer.as_entire_binding() },
        ],
    });

    (views, blur_binds, final_bind)
}
