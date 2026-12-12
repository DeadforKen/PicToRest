//! wgpu renderer: one image pipeline with per-photo uniforms and one UI
//! instanced pipeline for rectangles, thumbnails and bitmap text.

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;
use winit::event_loop::OwnedDisplayHandle;
use winit::window::Window;

use crate::decoder::DecodedImage;
use crate::error::{AppError, Result};
use crate::scene::{ImageDraw, Layer, Scene};
use crate::text;

/// Byte budget for GPU textures, evicted when the visible set changes.
const GPU_BUDGET: usize = 256 * 1024 * 1024;

/// Uniform block for one image draw. 96 bytes, 16-byte aligned.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ImageParams {
    rect: [f32; 4],
    uv_rect: [f32; 4],
    crop: [f32; 4],
    adjust: [f32; 4],
    extra: [f32; 4],
    flags: [f32; 4],
}

/// Per-instance UI vertex.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct UiVertex {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    /// Size in pixels (x, y) and corner radius in pixels (z).
    shape: [f32; 4],
}

impl UiVertex {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &wgpu::vertex_attr_array![
            0 => Float32x4,
            1 => Float32x4,
            2 => Float32x4,
            3 => Float32x4
        ],
    };
}

/// One uploaded photo texture plus its uniform buffer and bind group.
struct GpuImage {
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    bytes: usize,
}

/// Result of a presentation attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderStatus {
    Presented,
    Skipped,
}

/// GPU state owned by the UI thread.
pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    size: (u32, u32),
    image_pipeline: wgpu::RenderPipeline,
    image_layout: wgpu::BindGroupLayout,
    image_sampler: wgpu::Sampler,
    ui_pipeline: wgpu::RenderPipeline,
    ui_layout: wgpu::BindGroupLayout,
    ui_sampler: wgpu::Sampler,
    ui_bind_group: wgpu::BindGroup,
    ui_buffer: wgpu::Buffer,
    ui_capacity: usize,
    images: HashMap<u64, GpuImage>,
    gpu_bytes: usize,
    max_texture_side: u32,
    pub adapter_name: String,
}

/// Build and own the GPU resources for one window.
impl Renderer {
    pub fn new(
        window: Arc<Window>,
        display: OwnedDisplayHandle,
        font: &text::Font,
    ) -> Result<Self> {
        let instance = wgpu::Instance::new(
            wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(display)),
        );
        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(|e| AppError::Surface(format!("cannot create surface: {e}")))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            apply_limit_buckets: false,
        }))
        .map_err(|_| AppError::NoAdapter)?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("pictorest-device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .map_err(|e| AppError::Renderer(format!("cannot create device: {e}")))?;

        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let mut config = surface
            .get_default_config(&adapter, width, height)
            .ok_or_else(|| AppError::Surface("surface has no usable format".to_owned()))?;
        config.present_mode = wgpu::PresentMode::Fifo;
        config.desired_maximum_frame_latency = 2;
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pictorest-shaders"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<ImageParams>() as u64
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let image_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("image-pipeline-layout"),
                bind_group_layouts: &[Some(&image_layout)],
                immediate_size: 0,
            });
        let image_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("image-pipeline"),
            layout: Some(&image_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_image"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_image"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let ui_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let ui_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui-pipeline-layout"),
            bind_group_layouts: &[Some(&ui_layout)],
            immediate_size: 0,
        });
        let ui_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ui-pipeline"),
            layout: Some(&ui_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_ui"),
                compilation_options: Default::default(),
                buffers: &[Some(UiVertex::LAYOUT)],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_ui"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Glyph atlas built from the system font.
        let ui_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ui-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let ui_bind_group = upload_atlas(&device, &queue, &ui_layout, &ui_sampler, font);

        let ui_capacity = 4096;
        let ui_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui-vertices"),
            size: (ui_capacity * std::mem::size_of::<UiVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let image_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let max_texture_side = device.limits().max_texture_dimension_2d.min(16384);
        Ok(Self {
            device,
            queue,
            surface,
            config,
            size: (width, height),
            image_pipeline,
            image_layout,
            image_sampler,
            ui_pipeline,
            ui_layout,
            ui_sampler,
            ui_bind_group,
            ui_buffer,
            ui_capacity,
            images: HashMap::new(),
            gpu_bytes: 0,
            max_texture_side,
            adapter_name: format!("{} ({})", info.name, info.backend),
        })
    }

    pub fn surface_size(&self) -> (u32, u32) {
        self.size
    }

    /// Replace the glyph atlas, used when the display scale changes.
    pub fn set_font(&mut self, font: &text::Font) {
        self.ui_bind_group = upload_atlas(
            &self.device,
            &self.queue,
            &self.ui_layout,
            &self.ui_sampler,
            font,
        );
    }

    pub fn max_texture_side(&self) -> u32 {
        self.max_texture_side
    }

    /// Resize the swap chain. Zero-sized windows are clamped to 1x1.
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.size == (width, height) {
            return;
        }
        self.size = (width, height);
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Upload decoded pixels plus their prebuilt mip levels.
    ///
    /// Writing the levels here is a plain upload; the box filtering already
    /// happened on the loader thread.
    pub fn upload(&mut self, key: u64, image: &DecodedImage, mips: &[DecodedImage]) -> Result<()> {
        if image.width == 0 || image.height == 0 {
            return Err(AppError::EmptyImage);
        }
        if image.width > self.max_texture_side || image.height > self.max_texture_side {
            return Err(AppError::ImageTooLarge {
                width: image.width,
                height: image.height,
                max_side: self.max_texture_side,
                max_pixels: u64::from(self.max_texture_side).pow(2),
            });
        }
        if self.images.contains_key(&key) {
            return Ok(());
        }
        let expected = image.width as usize * image.height as usize * 4;
        if image.pixels.len() != expected {
            return Err(AppError::Renderer("pixel buffer is incomplete".to_owned()));
        }
        let levels = 1 + mips.len() as u32;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("photo-texture"),
            size: wgpu::Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &image.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(image.width * 4),
                rows_per_image: Some(image.height),
            },
            wgpu::Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
        );
        for (index, mip) in mips.iter().enumerate() {
            let expected = mip.width as usize * mip.height as usize * 4;
            if mip.pixels.len() != expected {
                break;
            }
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: index as u32 + 1,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &mip.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mip.width * 4),
                    rows_per_image: Some(mip.height),
                },
                wgpu::Extent3d {
                    width: mip.width,
                    height: mip.height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let uniform = ImageParams {
            rect: [0.0; 4],
            uv_rect: [0.0; 4],
            crop: [0.0; 4],
            adjust: [0.0; 4],
            extra: [0.0; 4],
            flags: [0.0; 4],
        };
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("image-uniform"),
                contents: bytemuck::bytes_of(&uniform),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image-bind-group"),
            layout: &self.image_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.image_sampler),
                },
            ],
        });
        // The mip chain adds about a third more bytes.
        let bytes = expected + expected / 3;
        if let Some(previous) = self.images.insert(
            key,
            GpuImage {
                uniform: buffer,
                bind_group,
                bytes,
            },
        ) {
            // Replacing a texture must not inflate the budget.
            self.gpu_bytes = self.gpu_bytes.saturating_sub(previous.bytes);
        }
        self.gpu_bytes = self.gpu_bytes.saturating_add(bytes);
        Ok(())
    }

    /// Drop every uploaded photo texture.
    pub fn clear_images(&mut self) {
        self.images.clear();
        self.gpu_bytes = 0;
    }

    /// True when the texture for `key` is already on the GPU.
    pub fn has_image(&self, key: u64) -> bool {
        self.images.contains_key(&key)
    }

    /// Bytes used by every uploaded photo.
    pub fn used_bytes(&self) -> usize {
        self.gpu_bytes
    }

    /// Bytes of one uploaded photo, when it is on the GPU.
    pub fn image_bytes(&self, key: u64) -> Option<usize> {
        self.images.get(&key).map(|image| image.bytes)
    }

    /// Drop textures outside `keep` when the budget is exceeded.
    pub fn trim(&mut self, keep: &[u64], budget: usize) {
        if self.gpu_bytes <= budget {
            return;
        }
        let stale: Vec<u64> = self
            .images
            .keys()
            .copied()
            .filter(|key| !keep.contains(key))
            .collect();
        for key in stale {
            if let Some(image) = self.images.remove(&key) {
                self.gpu_bytes = self.gpu_bytes.saturating_sub(image.bytes);
            }
            if self.gpu_bytes <= budget {
                break;
            }
        }
    }

    /// Draw one frame.
    pub fn render(&mut self, scene: &Scene) -> Result<RenderStatus> {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(RenderStatus::Skipped);
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(RenderStatus::Skipped);
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(AppError::Surface("surface validation error".to_owned()));
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("pictorest-frame"),
            });

        // Gather UI vertices for all layers in one buffer.
        let mut vertices: Vec<UiVertex> = Vec::new();
        let mut ui_runs: Vec<(usize, usize, Option<[f32; 4]>)> = Vec::new();
        for layer in &scene.layers {
            let start = vertices.len();
            for quad in &layer.quads {
                let pixel_w = (quad.rect[2] - quad.rect[0]).abs() * self.size.0 as f32 * 0.5;
                let pixel_h = (quad.rect[3] - quad.rect[1]).abs() * self.size.1 as f32 * 0.5;
                vertices.push(UiVertex {
                    rect: quad.rect,
                    uv: quad.uv,
                    color: quad.color,
                    shape: [pixel_w, pixel_h, quad.radius, 0.0],
                });
            }
            if vertices.len() > start {
                ui_runs.push((start, vertices.len() - start, layer.clip));
            }
        }
        if vertices.len() > self.ui_capacity {
            self.ui_capacity = vertices.len().next_power_of_two();
            self.ui_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ui-vertices"),
                size: (self.ui_capacity * std::mem::size_of::<UiVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !vertices.is_empty() {
            self.queue
                .write_buffer(&self.ui_buffer, 0, bytemuck::cast_slice(&vertices));
        }

        let clear = wgpu::Color {
            r: scene.clear[0],
            g: scene.clear[1],
            b: scene.clear[2],
            a: scene.clear[3],
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pictorest-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            pass.set_pipeline(&self.image_pipeline);
            for layer in &scene.layers {
                if !Self::apply_scissor(&mut pass, layer, self.size) {
                    continue;
                }
                for image in &layer.images {
                    if let Some(gpu) = self.images.get(&image.key) {
                        let params = Self::params_for(image);
                        self.queue
                            .write_buffer(&gpu.uniform, 0, bytemuck::bytes_of(&params));
                        pass.set_bind_group(0, &gpu.bind_group, &[]);
                        pass.draw(0..6, 0..1);
                    }
                }
            }

            pass.set_pipeline(&self.ui_pipeline);
            pass.set_bind_group(0, &self.ui_bind_group, &[]);
            pass.set_vertex_buffer(0, self.ui_buffer.slice(..));
            for (start, count, clip) in ui_runs {
                let layer = Layer {
                    clip,
                    images: Vec::new(),
                    quads: Vec::new(),
                };
                if !Self::apply_scissor(&mut pass, &layer, self.size) {
                    continue;
                }
                pass.draw(0..6, start as u32..(start + count) as u32);
            }
        }

        self.queue.submit([encoder.finish()]);
        self.queue.present(frame);
        Ok(RenderStatus::Presented)
    }

    fn apply_scissor(pass: &mut wgpu::RenderPass<'_>, layer: &Layer, size: (u32, u32)) -> bool {
        match layer.clip {
            Some(clip) => {
                let x = clip[0].max(0.0) as u32;
                let y = clip[1].max(0.0) as u32;
                let w = clip[2].max(0.0) as u32;
                let h = clip[3].max(0.0) as u32;
                let w = w.min(size.0.saturating_sub(x));
                let h = h.min(size.1.saturating_sub(y));
                if w == 0 || h == 0 {
                    return false;
                }
                pass.set_scissor_rect(x, y, w, h);
                true
            }
            None => {
                pass.set_scissor_rect(0, 0, size.0, size.1);
                true
            }
        }
    }

    fn params_for(image: &ImageDraw) -> ImageParams {
        let recipe = &image.recipe;
        let crop = recipe.crop.unwrap_or(crate::edit::CropRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        });
        ImageParams {
            rect: image.rect,
            uv_rect: image.uv_rect,
            crop: [crop.x, crop.y, crop.w, crop.h],
            adjust: [
                recipe.exposure,
                recipe.brightness,
                recipe.contrast,
                recipe.saturation,
            ],
            extra: [
                recipe.temperature,
                if recipe.invert { 1.0 } else { 0.0 },
                if recipe.grayscale { 1.0 } else { 0.0 },
                image.opacity.clamp(0.0, 1.0),
            ],
            flags: [
                f32::from(recipe.rotation),
                if recipe.flip_h { 1.0 } else { 0.0 },
                if recipe.flip_v { 1.0 } else { 0.0 },
                if recipe.crop.is_some() { 1.0 } else { 0.0 },
            ],
        }
    }
}

/// Budget used when trimming the GPU cache.
pub fn gpu_budget() -> usize {
    GPU_BUDGET
}

/// Create the glyph texture and its bind group from a rasterized font.
fn upload_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    font: &text::Font,
) -> wgpu::BindGroup {
    let (pixels, width, height) = font.atlas();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("glyph-atlas"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ui-bind-group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}
