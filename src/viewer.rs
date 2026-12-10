use crate::{Bindings, Graphics, Node, Result, native, platform, rendering, repaint};
use async_channel::Sender;
use futures_util::{FutureExt, select};
use slint::{
    ComponentHandle,
    platform::{
        self as slint_platform, EventLoopProxy, Platform, WindowAdapter, WindowEvent,
        WindowProperties,
    },
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};
use winio::primitive::{Layoutable, Point, Rect, Size};

type VisibilityHook = Box<dyn Fn(bool) -> Result<()>>;

pub enum HostEvent {
    Invoke(Box<dyn FnOnce() + Send>),
    Input(WindowEvent),
    Redraw,
    Resize,
    Quit,
    Visible(bool),
    Size(Size),
    Title(String),
    #[cfg(windows)]
    Idle,
    #[cfg(any(windows, target_os = "macos"))]
    Text(char),
}

pub(crate) struct Proxy(pub Sender<HostEvent>);
impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> std::result::Result<(), slint::EventLoopError> {
        self.0
            .try_send(HostEvent::Quit)
            .map_err(|_| slint::EventLoopError::EventLoopTerminated)
    }

    fn invoke_from_event_loop(
        &self,
        event: Box<dyn FnOnce() + Send>,
    ) -> std::result::Result<(), slint::EventLoopError> {
        self.0
            .try_send(HostEvent::Invoke(event))
            .map_err(|_| slint::EventLoopError::EventLoopTerminated)
    }
}

struct NativePlatform {
    viewer: Rc<Viewer>,
    created: Cell<bool>,
}

impl Platform for NativePlatform {
    fn create_window_adapter(
        &self,
    ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        if self.created.replace(true) {
            return Err("The native adapter hosts one Slint viewer window per process.".into());
        }
        Ok(self.viewer.clone())
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.viewer.events.clone())))
    }
}

/// Slint window and event bridge for consumers supplying their own main loop.
pub struct Viewer {
    window: slint::Window,
    renderer: rendering::SceneRenderer,
    events: Sender<HostEvent>,
    dirty: Cell<bool>,
    visible: Cell<bool>,
    size: Cell<slint::PhysicalSize>,
    scale: Cell<f32>,
    native_scale: Cell<f32>,
    zoom: Cell<f32>,
    pointer_inside: Cell<bool>,
    pointer: Cell<slint::LogicalPosition>,
    title_suffix: String,
    size_to_preferred: Cell<bool>,
    initial_client_size: Cell<Option<Size>>,
    visibility_hook: RefCell<Option<VisibilityHook>>,
    #[cfg(windows)]
    native: Option<Rc<RefCell<native::Window>>>,
}

impl WindowAdapter for Viewer {
    fn window(&self) -> &slint::Window {
        &self.window
    }
    fn renderer(&self) -> &dyn slint_platform::Renderer {
        self.renderer.as_renderer()
    }
    fn size(&self) -> slint::PhysicalSize {
        self.size.get()
    }

    fn set_visible(&self, on: bool) -> std::result::Result<(), slint::PlatformError> {
        if let Some(show) = self.visibility_hook.borrow().as_ref() {
            show(on).map_err(|error| slint::PlatformError::from(error.to_string()))?;
        } else {
            let _ = self.events.try_send(HostEvent::Visible(on));
        }
        self.visible.set(on);
        if on {
            self.request_redraw();
        }
        Ok(())
    }

    fn set_size(&self, size: slint::WindowSize) {
        let zoom = self.zoom.get();
        let size = size.to_logical(self.native_scale.get() * zoom);
        let _ = self.events.try_send(HostEvent::Size(Size::new(
            f64::from(size.width * zoom),
            f64::from(size.height * zoom),
        )));
    }

    fn request_redraw(&self) {
        if !self.dirty.replace(true) {
            let _ = self.events.try_send(HostEvent::Redraw);
        }
    }

    fn update_window_properties(&self, properties: WindowProperties<'_>) {
        if self.size_to_preferred.replace(false) {
            let size = properties.layout_constraints().preferred;
            self.initial_client_size.set(Some(Size::new(
                f64::from(size.width.max(1.)),
                f64::from(size.height.max(1.)),
            )));
        }
        let _ = self.events.try_send(HostEvent::Title(format!(
            "{}{}",
            properties.title(),
            self.title_suffix
        )));
    }

    #[cfg(windows)]
    fn window_handle_06(
        &self,
    ) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError>
    {
        use raw_window_handle::{HandleError, RawWindowHandle, Win32WindowHandle, WindowHandle};
        use winio::handle::AsWindow;
        let native = self
            .native
            .as_ref()
            .ok_or(HandleError::NotSupported)?
            .borrow();
        let hwnd = std::num::NonZeroIsize::new(native.as_window().as_win32() as isize)
            .ok_or(HandleError::Unavailable)?;
        // SAFETY: the Viewer owns the Winio window for at least the returned lifetime.
        Ok(unsafe {
            WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd)))
        })
    }

    #[cfg(windows)]
    fn display_handle_06(
        &self,
    ) -> std::result::Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError>
    {
        Ok(raw_window_handle::DisplayHandle::windows())
    }
}

impl Viewer {
    /// Run before constructing the first Slint window on the GUI thread.
    /// Use an unbounded channel so the window can enqueue notifications while
    /// the host is measuring or dispatching a native event.
    pub fn install(
        renderer: rendering::SceneRenderer,
        events: Sender<HostEvent>,
        title_suffix: impl Into<String>,
    ) -> Result<Rc<Self>> {
        let viewer = Self::new(renderer, events, title_suffix.into(), false, None)?;
        slint_platform::set_platform(Box::new(NativePlatform {
            viewer: viewer.clone(),
            created: Cell::new(false),
        }))?;
        Ok(viewer)
    }

    pub(crate) fn new(
        renderer: rendering::SceneRenderer,
        events: Sender<HostEvent>,
        title_suffix: String,
        size_to_preferred: bool,
        _native: Option<Rc<RefCell<native::Window>>>,
    ) -> Result<Rc<Self>> {
        if events.capacity().is_some() {
            return Err("The Slint viewer requires an unbounded event channel.".into());
        }
        Ok(Rc::new_cyclic(|weak: &std::rc::Weak<Self>| Self {
            window: slint::Window::new(weak.clone()),
            renderer,
            events,
            dirty: Cell::new(false),
            visible: Cell::new(false),
            size: Cell::new(slint::PhysicalSize::new(1, 1)),
            scale: Cell::new(1.),
            native_scale: Cell::new(1.),
            zoom: Cell::new(1.),
            pointer_inside: Cell::new(false),
            pointer: Cell::new(slint::LogicalPosition::default()),
            title_suffix,
            size_to_preferred: Cell::new(size_to_preferred),
            initial_client_size: Cell::new(None),
            visibility_hook: RefCell::default(),
            #[cfg(windows)]
            native: _native,
        }))
    }

    pub(crate) fn set_visibility_hook(&self, show: impl Fn(bool) -> Result<()> + 'static) {
        self.visibility_hook.replace(Some(Box::new(show)));
    }

    pub(crate) fn take_initial_client_size(&self) -> Option<Size> {
        self.initial_client_size.take()
    }

    pub fn visible(&self) -> bool {
        self.visible.get()
    }
    pub fn dirty(&self) -> bool {
        self.dirty.get()
    }
    pub fn pointer(&self) -> slint::LogicalPosition {
        self.pointer.get()
    }

    pub(crate) fn canvas_metrics(&self) -> (f64, u32, u32) {
        let pixels = self.size.get();
        (f64::from(self.native_scale.get()), pixels.width, pixels.height)
    }

    pub(crate) fn set_zoom(&self, multiplier: f32) {
        if multiplier.is_finite() && multiplier > 0. && self.zoom.replace(multiplier) != multiplier {
            self.request_redraw();
        }
    }

    /// Position the canvas in native client coordinates and update Slint's size and scale.
    pub fn layout(&self, canvas: &mut rendering::Canvas, bounds: Rect, scale: f32) -> Result<()> {
        if canvas.loc()? != bounds.origin {
            canvas.set_loc(bounds.origin)?;
        }
        if canvas.size()? != bounds.size {
            canvas.set_size(bounds.size)?;
        }
        let logical = slint::LogicalSize::new(
            bounds.size.width.max(1.) as f32,
            bounds.size.height.max(1.) as f32,
        );
        self.native_scale.set(scale);
        let zoom = self.zoom.get();
        let effective_scale = scale * zoom;
        let scale_changed = self.scale.replace(effective_scale) != effective_scale;
        if scale_changed {
            self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: effective_scale,
            });
        }
        let physical = logical.to_physical(scale);
        if self.size.replace(physical) != physical || scale_changed {
            self.window.dispatch_event(WindowEvent::Resized {
                size: slint::LogicalSize::new(logical.width / zoom, logical.height / zoom),
            });
            if scale_changed && self.pointer_inside.get() {
                let pointer = self.pointer.get();
                self.window.dispatch_event(WindowEvent::PointerMoved {
                    position: slint::LogicalPosition::new(pointer.x / zoom, pointer.y / zoom),
                });
            }
            self.request_redraw();
        }
        Ok(())
    }

    pub fn render(&self, surface: &mut rendering::Surface) -> Result<bool> {
        self.dirty.set(false);
        let presented = surface.render(&self.renderer, self.size.get())?;
        if !presented {
            self.dirty.set(true);
        }
        Ok(presented)
    }

    pub fn snapshot(&self, surface: &rendering::Surface, path: &std::path::Path) -> Result<()> {
        let result = surface.snapshot(&self.renderer, self.size.get(), path);
        self.request_redraw();
        result
    }

    pub(crate) fn snapshot_pixels(&self, surface: &rendering::Surface) -> Result<image::RgbaImage> {
        let result = surface.snapshot_pixels(&self.renderer, self.size.get());
        self.request_redraw();
        result
    }

    pub fn verify_colors(
        &self,
        surface: &rendering::Surface,
        output: &std::path::Path,
        expected_rgb: [u8; 3],
    ) -> Result<()> {
        let result = surface.verify_colors(&self.renderer, self.size.get(), output, expected_rgb);
        self.request_redraw();
        result
    }

    /// Return false when the viewer requests shutdown.
    pub fn dispatch(&self, event: HostEvent, window: &RefCell<native::Window>) -> Result<bool> {
        match event {
            HostEvent::Invoke(callback) => callback(),
            HostEvent::Input(mut event) => {
                let zoom = self.zoom.get();
                match &mut event {
                    WindowEvent::PointerMoved { position }
                    | WindowEvent::PointerPressed { position, .. }
                    | WindowEvent::PointerReleased { position, .. }
                    | WindowEvent::PointerScrolled { position, .. } => {
                        self.pointer_inside.set(true);
                        self.pointer.set(*position);
                        position.x /= zoom;
                        position.y /= zoom;
                    }
                    WindowEvent::PointerExited => self.pointer_inside.set(false),
                    _ => {}
                }
                if let WindowEvent::PointerScrolled { delta_x, delta_y, .. } = &mut event {
                    *delta_x /= zoom;
                    *delta_y /= zoom;
                }
                self.window.dispatch_event(event);
            }
            HostEvent::Visible(on) => {
                window.borrow_mut().set_visible(on)?;
                return Ok(on);
            }
            HostEvent::Quit => return Ok(false),
            HostEvent::Size(size) => platform::set_client_size(&mut window.borrow_mut(), size)?,
            HostEvent::Title(title) => window.borrow_mut().set_text(title)?,
            HostEvent::Resize => self.request_redraw(),
            HostEvent::Redraw => {}
            #[cfg(windows)]
            HostEvent::Idle => {}
            #[cfg(any(windows, target_os = "macos"))]
            HostEvent::Text(c) => {
                let text: slint::SharedString = c.to_string().into();
                self.window
                    .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                self.window
                    .dispatch_event(WindowEvent::KeyReleased { text });
            }
        }
        Ok(true)
    }
}

pub struct Options<'a> {
    /// Use a reverse-DNS identifier suitable for GTK's application ID.
    pub application_id: &'a str,
    pub client_size: Size,
    /// Optional GTK window minimum. Win32 keeps the system sizing behavior.
    pub gtk_minimum_size: Option<Size>,
    pub graphics: Graphics,
}

/// Run a generated Slint window with a measured native region above the viewer.
/// Create the component in the supplied factory after the adapter is installed.
pub fn run<U: ComponentHandle + 'static>(
    options: Options<'_>,
    create: impl FnOnce() -> std::result::Result<U, slint::PlatformError>,
    build: impl FnOnce(&U, &Bindings<U>) -> Result<Node>,
) -> Result<()> {
    winio::ui::App::builder()
        .name(options.application_id)
        .build()?
        .block_on(platform::drive(run_window(options, create, build)))
}

#[allow(clippy::await_holding_refcell_ref)]
async fn run_window<U: ComponentHandle + 'static>(
    options: Options<'_>,
    create: impl FnOnce() -> std::result::Result<U, slint::PlatformError>,
    build: impl FnOnce(&U, &Bindings<U>) -> Result<Node>,
) -> Result<()> {
    let window = Rc::new(RefCell::new(native::Window::new()?));
    platform::configure_main(&window.borrow(), options.gtk_minimum_size)?;
    platform::set_client_size(&mut window.borrow_mut(), options.client_size)?;
    let (mut surface, renderer) =
        rendering::Surface::new(&window.borrow(), options.graphics).await?;
    let (sender, events) = async_channel::unbounded();
    #[cfg(target_os = "macos")]
    let _size_events = platform::connect_size_events(&window.borrow(), &sender)?;
    #[cfg(not(target_os = "macos"))]
    platform::connect_size_events(&window.borrow(), &sender)?;
    #[cfg(any(windows, target_os = "macos"))]
    let _canvas_events = platform::connect_canvas(&surface.canvas, &window.borrow(), &sender)?;
    #[cfg(target_os = "linux")]
    platform::connect_canvas(&surface.canvas, &window.borrow(), &sender)?;
    let viewer = Viewer::install(renderer, sender, "")?;
    let ui = create()?;
    let bindings = Bindings::new(window.clone(), "main");
    let mut root = build(&ui, &bindings)?;
    bindings.finish()?;
    ui.show()?;

    let mut retry = repaint::Retry::default();
    enum Event {
        Host(HostEvent),
        Control(&'static str),
        NativeChange(Rc<dyn crate::widget_layout::WidgetLayout>),
        Close,
        Tick,
    }
    loop {
        slint_platform::update_timers_and_animations();
        bindings.sync(&ui, true)?;
        let size = window.borrow().client_size()?;
        let header = root.preferred_size()?.height;
        root.set_rect(Rect::new(
            Point::new(8., 8.),
            Size::new((size.width - 16.).max(1.), header),
        ))?;
        let top = header + 16.;
        viewer.layout(
            &mut surface.canvas,
            Rect::new(
                Point::new(0., top),
                Size::new(size.width.max(1.), (size.height - top).max(1.)),
            ),
            platform::scale(&window.borrow()),
        )?;
        if viewer.visible()
            && viewer.dirty()
            && window.borrow().is_visible()?
            && retry.ready(Instant::now())
        {
            let presented = viewer.render(&mut surface)?;
            retry.record(presented, Instant::now());
        }
        let animation =
            viewer.window().has_active_animations() && retry.delay(Instant::now()).is_none();
        let delay = [
            slint_platform::duration_until_next_timer_update(),
            animation.then_some(Duration::from_millis(16)),
            retry.delay(Instant::now()),
        ]
        .into_iter()
        .flatten()
        .min();
        let event = {
            let window = window.borrow();
            select! {
                event = events.recv().fuse() => Event::Host(event?),
                id = bindings.wait_event().fuse() => Event::Control(id),
                widget = root.wait_native_change().fuse() => Event::NativeChange(widget),
                _ = window.wait_close().fuse() => Event::Close,
                _ = window.wait_size().fuse() => Event::Host(HostEvent::Resize),
                event = platform::canvas_event(&surface.canvas, viewer.pointer()).fuse() => Event::Host(event),
                result = platform::wait_timer(delay).fuse() => { result?; Event::Tick },
            }
        };
        match event {
            Event::Host(event) => {
                if !viewer.dispatch(event, &window)? {
                    break;
                }
            }
            Event::Control(id) => bindings.handle(&ui, id)?,
            Event::NativeChange(widget) => widget.publish_change()?,
            Event::Close => viewer.window().dispatch_event(WindowEvent::CloseRequested),
            Event::Tick => {
                if viewer.window().has_active_animations() {
                    viewer.request_redraw();
                }
            }
        }
    }
    events.close();
    window.borrow_mut().set_visible(false)?;
    Ok(())
}
