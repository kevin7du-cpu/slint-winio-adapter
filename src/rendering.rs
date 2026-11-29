//! A renderer choice never changes which controls belong to Winio or Slint.
use super::{Result, color, native};
/// Selects the renderer for the Slint content area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Graphics {
    #[default]
    Automatic,
    Wgpu,
    Software,
}
use slint::{
    platform::{
        Renderer,
        femtovg_renderer::FemtoVGWGPURenderer,
        software_renderer::{RepaintBufferType, SoftwareRenderer},
    },
    wgpu_30::wgpu,
};
use std::borrow::Cow;
use winio::primitive::{Point, Rect, Size};

pub enum SceneRenderer {
    Gpu(Box<FemtoVGWGPURenderer>),
    Software(Box<SoftwareRenderer>),
}
impl SceneRenderer {
    pub fn as_renderer(&self) -> &dyn Renderer {
        match self {
            Self::Gpu(r) => r.as_ref(),
            Self::Software(r) => r.as_ref(),
        }
    }
}
pub enum Canvas {
    Gpu(Box<native::WgpuCanvas>),
    Software(Box<native::Canvas>),
}
macro_rules! forward {
    ($self:expr, $method:ident $(, $arg:expr)*) => {
        match $self { Canvas::Gpu(c) => c.$method($($arg),*), Canvas::Software(c) => c.$method($($arg),*) }
    };
}
impl Canvas {
    pub fn loc(&self) -> Result<Point> {
        Ok(forward!(self, loc)?)
    }
    pub fn size(&self) -> Result<Size> {
        Ok(forward!(self, size)?)
    }
    pub fn set_loc(&mut self, value: Point) -> Result<()> {
        Ok(forward!(self, set_loc, value)?)
    }
    pub fn set_size(&mut self, value: Size) -> Result<()> {
        Ok(forward!(self, set_size, value)?)
    }
    #[cfg(target_os = "linux")]
    pub fn gtk_widget(&self) -> &gtk4::Widget {
        use winio::handle::AsWidget;
        match self {
            Self::Gpu(c) => c.as_widget().to_gtk(),
            Self::Software(c) => c.as_widget().to_gtk(),
        }
    }
}
struct Gpu {
    #[cfg(windows)]
    presentation: super::platform::surface::Presentation,
    #[cfg(windows)]
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    color: color::ColorBridge,
}
pub struct Surface {
    // Any native wgpu surface must be released before its Winio HWND is destroyed.
    gpu: Option<Gpu>,
    pub canvas: Canvas,
    pixels: Option<slint::SharedPixelBuffer<slint::Rgb8Pixel>>,
    pub description: String,
}
impl Surface {
    pub async fn new(window: &native::Window, choice: Graphics) -> Result<(Self, SceneRenderer)> {
        let reason =
            if choice != Graphics::Software {
                match Self::gpu(window, choice).await {
                    Ok(value) => return Ok(value),
                    Err(e) if choice == Graphics::Automatic => format!("Automatic: {e}"),
                    Err(e) => return Err(format!(
                        "GPU (wgpu) could not start: {e}. Select Software or Automatic graphics."
                    )
                    .into()),
                }
            } else {
                "selected in Advanced Graphics".into()
            };
        let renderer =
            SoftwareRenderer::new_with_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
        let canvas = native::Canvas::new(window)?;
        Ok((
            Self {
                canvas: Canvas::Software(Box::new(canvas)),
                gpu: None,
                pixels: None,
                description: format!("Software · {reason}"),
            },
            SceneRenderer::Software(Box::new(renderer)),
        ))
    }
    async fn gpu(window: &native::Window, choice: Graphics) -> Result<(Self, SceneRenderer)> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: if cfg!(windows) {
                wgpu::Backends::DX12 | wgpu::Backends::VULKAN
            } else {
                wgpu::Backends::VULKAN
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let mut canvas = native::WgpuCanvas::new(window)?;
        #[cfg(windows)]
        let presentation = super::platform::surface::Presentation::new(&instance, &canvas)?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                // A device that renders offscreen is not necessarily compatible
                // with this native child window. Select against the real surface.
                #[cfg(windows)]
                compatible_surface: Some(presentation.surface()),
                ..Default::default()
            })
            .await?;
        let info = adapter.get_info();
        if choice == Graphics::Automatic && info.device_type == wgpu::DeviceType::Cpu {
            return Err("only a CPU graphics adapter is available".into());
        }
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await?;
        canvas.bind(&instance, &adapter);
        let renderer = FemtoVGWGPURenderer::new(instance, device.clone(), queue.clone())?;
        Ok((
            Self {
                canvas: Canvas::Gpu(Box::new(canvas)),
                gpu: Some(Gpu {
                    #[cfg(windows)]
                    presentation,
                    #[cfg(windows)]
                    adapter,
                    device,
                    queue,
                    color: color::ColorBridge::default(),
                }),
                pixels: None,
                description: format!(
                    "GPU (wgpu) · {} · {:?} · {:?}",
                    info.name, info.device_type, info.backend
                ),
            },
            SceneRenderer::Gpu(Box::new(renderer)),
        ))
    }
    /// False means the presentation surface is temporarily unavailable.
    pub fn render(&mut self, renderer: &SceneRenderer, size: slint::PhysicalSize) -> Result<bool> {
        match (&mut self.canvas, renderer) {
            (Canvas::Gpu(canvas), SceneRenderer::Gpu(renderer)) => {
                let gpu = self.gpu.as_mut().ok_or("Missing GPU state")?;
                #[cfg(windows)]
                let acquired = gpu.presentation.acquire(&gpu.device, &gpu.adapter, size)?;
                #[cfg(not(windows))]
                let acquired = canvas.acquire(&gpu.device);
                if let Some((texture, view, format)) = acquired {
                    gpu.color
                        .render(renderer, &gpu.device, &gpu.queue, &texture, &view, format)?;
                    #[cfg(windows)]
                    {
                        let _ = canvas;
                        gpu.presentation.present(&gpu.queue);
                    }
                    #[cfg(not(windows))]
                    canvas.present(&gpu.queue)?;
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            (Canvas::Software(canvas), SceneRenderer::Software(renderer)) => {
                let logical_size = canvas.size()?;
                // GTK allocates the DrawingArea after the first visible/layout event.
                // Drawing a zero-sized destination produces Cairo's InvalidMatrix error.
                if logical_size.width < 1. || logical_size.height < 1. {
                    return Ok(false);
                }
                validate_size(size)?;
                if self
                    .pixels
                    .as_ref()
                    .is_none_or(|b| b.width() != size.width || b.height() != size.height)
                {
                    self.pixels = Some(slint::SharedPixelBuffer::new(size.width, size.height));
                    renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
                }
                let pixels = self
                    .pixels
                    .as_mut()
                    .ok_or("Missing software pixel buffer")?;
                renderer.render(pixels.make_mut_slice(), size.width as usize);
                renderer.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
                let bitmap =
                    image::RgbImage::from_raw(size.width, size.height, pixels.as_bytes().to_vec())
                        .ok_or("Invalid software frame size")?;
                let bounds = Rect::new(Point::zero(), logical_size);
                let mut context = canvas.context()?;
                let image =
                    context.create_image(Cow::Owned(image::DynamicImage::ImageRgb8(bitmap)))?;
                context.draw_image(&image, bounds, None)?;
                context.close()?;
                Ok(true)
            }
            _ => Err("Canvas and Slint renderer do not match".into()),
        }
    }
    pub fn verify_colors(
        &self,
        renderer: &SceneRenderer,
        size: slint::PhysicalSize,
        directory: &std::path::Path,
        expected_rgb: [u8; 3],
    ) -> Result<()> {
        match renderer {
            SceneRenderer::Gpu(renderer) => {
                let gpu = self.gpu.as_ref().ok_or("Missing GPU state")?;
                color::verify(
                    renderer,
                    &gpu.device,
                    &gpu.queue,
                    size,
                    directory,
                    expected_rgb,
                )
            }
            SceneRenderer::Software(renderer) => {
                validate_size(size)?;
                let mut shot =
                    slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(size.width, size.height);
                renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
                renderer.render(shot.make_mut_slice(), size.width as usize);
                // The next presentation frame uses a different buffer and needs a full repaint.
                renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
                let image = image::RgbImage::from_raw(
                    shot.width(),
                    shot.height(),
                    shot.as_bytes().to_vec(),
                )
                .ok_or("Invalid snapshot")?;
                image.save(directory.join("viewer-colors-software.png"))?;
                let nearest = image
                    .enumerate_pixels()
                    .filter(|(x, y, _)| *x < 40 && *y < 35)
                    .map(|(_, _, p)| {
                        p.0.iter()
                            .take(3)
                            .zip(expected_rgb)
                            .map(|(a, b)| u16::from(a.abs_diff(b)))
                            .sum::<u16>()
                    })
                    .min()
                    .unwrap_or(u16::MAX);
                std::fs::write(
                    directory.join("color-regression.txt"),
                    format!(
                        "Software RGB target: {expected_rgb:?}\nNearest summed channel error: {nearest}\n"
                    ),
                )?;
                if nearest > 18 {
                    return Err(format!("Software color regression: error {nearest}").into());
                }
                Ok(())
            }
        }
    }
    pub fn snapshot(
        &self,
        renderer: &SceneRenderer,
        size: slint::PhysicalSize,
        path: &std::path::Path,
    ) -> Result<()> {
        validate_size(size)?;
        match renderer {
            SceneRenderer::Gpu(renderer) => {
                let gpu = self.gpu.as_ref().ok_or("Missing GPU state")?;
                let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("PaperDesk live scene snapshot"),
                    size: wgpu::Extent3d {
                        width: size.width,
                        height: size.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                renderer.render_to_texture(&texture)?;
                color::readback(&gpu.device, &gpu.queue, &texture)?.save(path)?;
            }
            SceneRenderer::Software(renderer) => {
                let mut shot =
                    slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(size.width, size.height);
                renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
                renderer.render(shot.make_mut_slice(), size.width as usize);
                renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
                image::RgbImage::from_raw(size.width, size.height, shot.as_bytes().to_vec())
                    .ok_or("Invalid snapshot size")?
                    .save(path)?;
            }
        }
        Ok(())
    }
}
fn validate_size(size: slint::PhysicalSize) -> Result<()> {
    // Avoid allocating an unbounded frame after a corrupt or extreme resize event.
    if size.width == 0
        || size.height == 0
        || u64::from(size.width) * u64::from(size.height) > 32_000_000
    {
        return Err("Viewer dimensions must fit within 32 million pixels".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn software_frame_allocation_is_bounded() {
        assert!(validate_size(slint::PhysicalSize::new(3840, 2160)).is_ok());
        assert!(validate_size(slint::PhysicalSize::new(0, 50)).is_err());
        assert!(validate_size(slint::PhysicalSize::new(u32::MAX, u32::MAX)).is_err());
    }
}
