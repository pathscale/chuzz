use super::buffer::map_read_with;
use super::resources::{ALLOCATION_LIMIT, checked, decode};
use super::*;
use blitz_dom::node::RasterImageData;

#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Configuration {
    pub generation: u64,
    pub format: String,
    pub usage: u32,
    pub alpha_mode: String,
    pub view_formats: Vec<String>,
    pub width: u32,
    pub height: u32,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Current {
    canvas: u64,
    generation: u64,
    width: u32,
    height: u32,
    #[serde(default)]
    reuse: bool,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Present {
    canvas: u64,
    generation: u64,
}

pub(super) struct Frame {
    pub canvas: u64,
    pub generation: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Option<Arc<Vec<u8>>>,
}

pub(super) struct Readback {
    canvas: u64,
    generation: u64,
    buffer: Arc<wgpu::Buffer>,
}

impl DeviceConnection {
    pub(super) fn clear_canvas_readback(&self) {
        let readback = lock(&self.canvas_readback).take();
        drop(readback);
    }

    fn release_canvas_readback(&self, canvas: u64) {
        let mut slot = lock(&self.canvas_readback);
        if slot
            .as_ref()
            .is_some_and(|readback| readback.canvas == canvas)
        {
            let readback = slot.take();
            drop(slot);
            drop(readback);
        }
    }

    fn publish_frame(&self, frame: Frame) {
        if let Some(owner) = self.owner.upgrade() {
            let mut owner = lock(&owner);
            if self.lost.load(Ordering::Acquire) && frame.rgba.is_some() {
                return;
            }
            match &frame.rgba {
                Some(rgba) => {
                    let image = Arc::new(RasterImageData::new(
                        frame.width,
                        frame.height,
                        Arc::clone(rgba),
                    ));
                    owner
                        .images
                        .canvases
                        .insert(frame.canvas, (frame.generation, image));
                }
                None => {
                    owner.images.canvases.remove(&frame.canvas);
                }
            }
            // Keep at most the latest completed frame for each canvas.
            owner.frames.insert(frame.canvas, frame);
        }
    }

    pub(super) fn configure_canvas(&self, canvas: u64, args: Value) -> Result<Value, GpuError> {
        let configuration: Configuration = decode(args)?;
        if !matches!(configuration.format.as_str(), "rgba8unorm" | "bgra8unorm") {
            return Err(GpuError::validation(format!(
                "not implemented in chuzz: GPUCanvasConfiguration.format.{}",
                configuration.format
            )));
        }
        if !matches!(
            configuration.alpha_mode.as_str(),
            "opaque" | "premultiplied"
        ) {
            return Err(GpuError::validation("invalid GPUCanvasAlphaMode"));
        }
        if configuration.usage == 0 || configuration.usage & !31 != 0 {
            return Err(GpuError::validation("invalid GPUTextureUsage"));
        }
        for view in &configuration.view_formats {
            if view != &configuration.format && view != &format!("{}-srgb", configuration.format) {
                return Err(GpuError::validation("invalid canvas viewFormats"));
            }
        }
        let bytes = (u64::from(configuration.width) * u64::from(configuration.height))
            .checked_mul(4)
            .filter(|&bytes| bytes <= ALLOCATION_LIMIT)
            .ok_or_else(|| {
                GpuError::validation("WebGPU canvas allocation limit reached in chuzz")
            })?;
        {
            let mut resources = self.resources();
            if !resources.canvases.contains_key(&canvas) && resources.canvases.len() >= 64 {
                return Err(GpuError::validation("WebGPU canvas limit reached in chuzz"));
            }
            resources.release_canvas(canvas);
            resources.canvases.insert(canvas, configuration.clone());
        }
        self.release_canvas_readback(canvas);
        // Install a raster with the drawing-buffer dimensions immediately.
        // This supplies the replaced-element image path before the first submit.
        let mut rgba = vec![0; bytes as usize];
        if configuration.alpha_mode == "opaque" {
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }
        self.publish_frame(Frame {
            canvas,
            generation: configuration.generation,
            width: configuration.width,
            height: configuration.height,
            rgba: (bytes != 0).then(|| Arc::new(rgba)),
        });
        Ok(Value::Null)
    }

    pub(super) fn unconfigure_canvas(&self, canvas: u64, args: Value) -> Result<Value, GpuError> {
        let generation: u64 = decode(args)?;
        self.resources().release_canvas(canvas);
        self.release_canvas_readback(canvas);
        self.publish_frame(Frame {
            canvas,
            generation,
            width: 0,
            height: 0,
            rgba: None,
        });
        Ok(Value::Null)
    }

    pub(super) async fn current_texture(
        &self,
        handle: u64,
        args: Value,
    ) -> Result<Value, GpuError> {
        let current: Current = decode(args)?;
        let configuration = self
            .resources()
            .canvases
            .get(&current.canvas)
            .cloned()
            .filter(|configuration| configuration.generation == current.generation)
            .ok_or_else(|| GpuError::validation("GPUCanvasContext is not configured"))?;
        if current.width != configuration.width || current.height != configuration.height {
            return Err(GpuError::validation("canvas drawing buffer was resized"));
        }
        if current.reuse
            && self
                .resources()
                .textures
                .get(&handle)
                .is_some_and(|entry| entry.canvas == Some((current.canvas, current.generation)))
        {
            return Ok(Value::Null);
        }
        self.create_texture_options(
            handle,
            texture::Options {
                label: "chuzz canvas current texture".to_owned(),
                size: [current.width, current.height, 1],
                mip_level_count: 1,
                sample_count: 1,
                dimension: "2d".to_owned(),
                format: configuration.format,
                // COPY_SRC is private implementation usage for CPU capture.
                usage: configuration.usage | wgpu::TextureUsages::COPY_SRC.bits(),
                view_formats: configuration.view_formats,
            },
            Some((current.canvas, current.generation)),
        )
        .await
    }

    pub(super) async fn present_canvas(&self, handle: u64, args: Value) -> Result<Value, GpuError> {
        let present: Present = decode(args)?;
        let (entry, configuration) = {
            let mut resources = self.resources();
            let configuration = resources
                .canvases
                .get(&present.canvas)
                .cloned()
                .filter(|configuration| configuration.generation == present.generation)
                .ok_or_else(|| GpuError::validation("GPUCanvasContext is not configured"))?;
            if !resources
                .textures
                .get(&handle)
                .is_some_and(|entry| entry.canvas == Some((present.canvas, present.generation)))
            {
                return Err(GpuError::validation("invalid canvas current texture"));
            }
            let entry = resources
                .remove_texture(handle)
                .ok_or_else(|| GpuError::validation("invalid canvas current texture"))?;
            (entry, configuration)
        };
        let texture = entry.texture;
        let width = texture.width();
        let height = texture.height();
        let row = width
            .checked_mul(4)
            .ok_or_else(|| GpuError::validation("canvas row overflow"))?;
        let padded = row
            .div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            .checked_mul(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            .ok_or_else(|| GpuError::validation("canvas row overflow"))?;
        let bytes = u64::from(padded) * u64::from(height);
        if bytes == 0 || bytes > ALLOCATION_LIMIT {
            return Err(GpuError::validation(
                "WebGPU canvas readback limit reached in chuzz",
            ));
        }

        // The ordered worker owns the buffer until the copy and map finish.
        // Cancellation or any failure drops it without returning it to the slot.
        let cached = lock(&self.canvas_readback).take();
        let reusable = cached.filter(|readback| {
            readback.canvas == present.canvas
                && readback.generation == present.generation
                && readback.buffer.size() == bytes
        });
        let buffer = checked(&self.device, || {
            let buffer = reusable.map_or_else(
                || {
                    Arc::new(self.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("chuzz canvas readback"),
                        size: bytes,
                        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                        mapped_at_creation: false,
                    }))
                },
                |readback| readback.buffer,
            );
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("chuzz canvas readback"),
                });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            self.submit_gpu([encoder.finish()]);
            buffer
        })
        .await?;
        let rgba = map_read_with(&self.device, Arc::clone(&buffer), 0..bytes, |readback| {
            let mut rgba = Vec::with_capacity(row as usize * height as usize);
            let bgra = configuration.format == "bgra8unorm";
            // Only copied texels leave this private buffer. Row padding
            // and the trailing alignment bytes never enter the raster.
            for source in readback.chunks_exact(padded as usize) {
                for pixel in source[..row as usize].as_chunks::<4>().0 {
                    let mut pixel = [pixel[0], pixel[1], pixel[2], pixel[3]];
                    if bgra {
                        pixel.swap(0, 2);
                    }
                    if configuration.alpha_mode == "opaque" {
                        pixel[3] = 255;
                    } else {
                        // Blitz raster images contain straight RGBA. WebGPU's
                        // premultiplied canvas storage must be converted once.
                        let alpha = u32::from(pixel[3]);
                        if alpha == 0 {
                            pixel[..3].fill(0);
                        } else if alpha < 255 {
                            for channel in &mut pixel[..3] {
                                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha)
                                    .min(255) as u8;
                            }
                        }
                    }
                    rgba.extend_from_slice(&pixel);
                }
            }
            rgba
        })
        .await?;
        checked(&self.device, || buffer.unmap()).await?;
        texture.destroy();
        if !self
            .resources()
            .canvases
            .get(&present.canvas)
            .is_some_and(|current| current.generation == present.generation)
        {
            return Err(GpuError::validation("GPUCanvasContext is not configured"));
        }
        {
            let mut slot = lock(&self.canvas_readback);
            if self.lost.load(Ordering::Acquire) {
                return Err(GpuError::validation("GPUDevice is lost or destroyed"));
            }
            *slot = Some(Readback {
                canvas: present.canvas,
                generation: present.generation,
                buffer,
            });
        }
        self.publish_frame(Frame {
            canvas: present.canvas,
            generation: present.generation,
            width,
            height,
            rgba: Some(Arc::new(rgba)),
        });
        Ok(Value::Null)
    }
}
