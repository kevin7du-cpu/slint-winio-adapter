//! Keep display-encoded FemtoVG pixels unchanged on both UNORM and sRGB surfaces.
use super::Result;
use slint::{platform::femtovg_renderer::FemtoVGWGPURenderer, wgpu_30::wgpu};

#[derive(Default)]
pub struct ColorBridge {
    intermediate: Option<(
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::util::TextureBlitter,
        wgpu::TextureFormat,
    )>,
}
impl ColorBridge {
    pub fn render(
        &mut self,
        renderer: &FemtoVGWGPURenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) -> Result<()> {
        if !texture.format().is_srgb() {
            // GTK supplies an sRGB view over a UNORM texture. Using that view would
            // encode FemtoVG's already encoded colors again and wash out the scene.
            renderer.render_to_texture(texture)?;
        } else {
            // Windows presents an sRGB surface. Render to UNORM, then sample an
            // sRGB view: sampling decodes and presentation encodes exactly once.
            let size = texture.size();
            if self
                .intermediate
                .as_ref()
                .is_none_or(|(t, _, _, f)| t.size() != size || *f != format)
            {
                let t = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("PaperDesk display colors"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[wgpu::TextureFormat::Rgba8UnormSrgb],
                });
                let v = t.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(wgpu::TextureFormat::Rgba8UnormSrgb),
                    ..Default::default()
                });
                self.intermediate = Some((
                    t,
                    v,
                    wgpu::util::TextureBlitter::new(device, format),
                    format,
                ));
            }
            if let Some((t, v, blitter, _)) = &self.intermediate {
                renderer.render_to_texture(t)?;
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("PaperDesk color-preserving presentation"),
                });
                blitter.copy(device, &mut encoder, v, view);
                queue.submit([encoder.finish()]);
            }
        }
        Ok(())
    }
}

/// Exercise both presentation paths on the live GPU using the same Slint scene.
/// Check a known opaque fixture color to detect double encoding.
pub fn verify(
    renderer: &FemtoVGWGPURenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    size: slint::PhysicalSize,
    directory: &std::path::Path,
    expected_rgb: [u8; 3],
) -> Result<()> {
    let extent = wgpu::Extent3d {
        width: size.width.max(1),
        height: size.height.max(1),
        depth_or_array_layers: 1,
    };
    if extent.width > 8000 || extent.height > 8000 {
        return Err("Color test canvas is too large".into());
    }
    let mut shots = Vec::new();
    for (name, format) in [
        ("unorm", wgpu::TextureFormat::Rgba8Unorm),
        ("srgb", wgpu::TextureFormat::Rgba8UnormSrgb),
    ] {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("PaperDesk color regression target"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[wgpu::TextureFormat::Rgba8UnormSrgb],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(wgpu::TextureFormat::Rgba8UnormSrgb),
            ..Default::default()
        });
        ColorBridge::default().render(
            renderer,
            device,
            queue,
            &texture,
            &view,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        )?;
        let shot = readback(device, queue, &texture)?;
        shot.save(directory.join(format!("viewer-colors-{name}.png")))?;
        shots.push(shot);
    }
    let a = shots.first().ok_or("Missing UNORM test image")?;
    let b = shots.get(1).ok_or("Missing sRGB test image")?;
    let max_difference = a
        .as_raw()
        .iter()
        .zip(b.as_raw())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    let mut nearest = u16::MAX;
    for (x, y, pixel) in a.enumerate_pixels() {
        if x < 40 && y < 35 {
            let error = pixel
                .0
                .iter()
                .take(3)
                .zip(expected_rgb)
                .map(|(a, b)| u16::from(a.abs_diff(b)))
                .sum();
            nearest = nearest.min(error);
        }
    }
    std::fs::write(
        directory.join("color-regression.txt"),
        format!(
            "RGB target: {expected_rgb:?}\nNearest summed channel error: {nearest}\nUNORM vs sRGB maximum channel difference: {max_difference}\n"
        ),
    )?;
    if nearest > 18 || max_difference > 3 {
        return Err(format!("Color regression: expected-color error {nearest}, presentation-path difference {max_difference}").into());
    }
    Ok(())
}
pub(super) fn readback(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Result<image::RgbaImage> {
    let extent = texture.size();
    let row = extent.width * 4;
    let stride = row.div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("PaperDesk color test readback"),
        size: u64::from(stride) * u64::from(extent.height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(extent.height),
            },
        },
        extent,
    );
    queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(std::time::Duration::from_secs(20)),
    })?;
    rx.recv_timeout(std::time::Duration::from_secs(1))??;
    let mapped = buffer.slice(..).get_mapped_range()?;
    let mut pixels = Vec::with_capacity((row * extent.height) as usize);
    for row_data in mapped.chunks_exact(stride as usize) {
        pixels.extend_from_slice(
            row_data
                .get(..row as usize)
                .ok_or("Incomplete GPU readback row")?,
        );
    }
    drop(mapped);
    buffer.unmap();
    image::RgbaImage::from_raw(extent.width, extent.height, pixels)
        .ok_or_else(|| "Invalid GPU image dimensions".into())
}
