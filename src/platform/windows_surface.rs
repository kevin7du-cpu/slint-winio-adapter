//! Application-owned wgpu presentation on Winio's native canvas handle.
//! Keep surface status visible: Winio's beta acquire API reduces every status
//! to Option, including usable suboptimal frames and reconfiguration requests.
use super::{Result, native};
use slint::wgpu_30::wgpu;
use winio::handle::AsWidget;

pub struct Presentation {
    surface: wgpu::Surface<'static>,
    config: Option<wgpu::SurfaceConfiguration>,
    frame: Option<wgpu::SurfaceTexture>,
    last_status: &'static str,
}
impl Presentation {
    pub fn surface(&self) -> &wgpu::Surface<'static> {
        &self.surface
    }
    pub fn new(instance: &wgpu::Instance, canvas: &native::WgpuCanvas) -> Result<Self> {
        use wgpu::rwh::{
            RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
        };
        let handle = canvas.as_widget().as_win32();
        let hwnd = std::num::NonZero::new(handle as isize)
            .ok_or("The native page canvas has no window handle")?;
        let mut native_handle = Win32WindowHandle::new(hwnd);
        // wgpu's Vulkan backend requires the module instance as well as HWND.
        // Winio beta omits it, so a Vulkan device could render offscreen while
        // the native surface was created for DX12 only and never displayed.
        native_handle.hinstance = std::num::NonZero::new(unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                handle,
                windows_sys::Win32::UI::WindowsAndMessaging::GWLP_HINSTANCE,
            )
        });
        // Surface is dropped before Canvas by rendering::Surface field order.
        // Both stay on the UI thread, and Winio owns this HWND for that lifetime.
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
                raw_window_handle: RawWindowHandle::Win32(native_handle),
            })
        }?;
        Ok(Self {
            surface,
            config: None,
            frame: None,
            last_status: "",
        })
    }
    pub fn acquire(
        &mut self,
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        size: slint::PhysicalSize,
    ) -> Result<Option<(wgpu::Texture, wgpu::TextureView, wgpu::TextureFormat)>> {
        if self
            .config
            .as_ref()
            .is_none_or(|c| c.width != size.width || c.height != size.height)
        {
            self.frame = None;
            let mut config = self
                .surface
                .get_default_config(adapter, size.width.max(1), size.height.max(1))
                .ok_or("The graphics adapter cannot present to the native page canvas")?;
            config.present_mode = wgpu::PresentMode::AutoVsync;
            self.surface.configure(device, &config);
            self.config = Some(config);
        }
        let (frame, reconfigure) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            status => {
                let label = match status {
                    wgpu::CurrentSurfaceTexture::Outdated => "outdated",
                    wgpu::CurrentSurfaceTexture::Lost => "lost",
                    wgpu::CurrentSurfaceTexture::Occluded => "occluded",
                    wgpu::CurrentSurfaceTexture::Timeout => "timeout",
                    _ => return Err(
                        "The GPU rejected the native page surface; use Advanced Graphics: Software"
                            .into(),
                    ),
                };
                if matches!(
                    status,
                    wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost
                ) {
                    self.config = None;
                }
                if self.last_status != label {
                    eprintln!("PaperDesk native page surface: {label}");
                    self.last_status = label;
                }
                return Ok(None);
            }
        };
        self.last_status = "presenting";
        let format = frame.texture.format();
        let texture = frame.texture.clone();
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.frame = Some(frame);
        if reconfigure {
            self.config = None;
        }
        Ok(Some((texture, view, format)))
    }
    pub fn present(&mut self, queue: &wgpu::Queue) {
        if let Some(frame) = self.frame.take() {
            queue.present(frame);
        }
    }
}
