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
    #[cfg(windows)]
    Text(char),
}

struct Proxy(Sender<HostEvent>);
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
    pointer: Cell<slint::LogicalPosition>,
    title_suffix: String,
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
        self.visible.set(on);
        let _ = self.events.try_send(HostEvent::Visible(on));
        if on {
            self.request_redraw();
        }
        Ok(())
    }

    fn set_size(&self, size: slint::WindowSize) {
        let size = size.to_logical(self.scale.get());
        let _ = self.events.try_send(HostEvent::Size(Size::new(
            f64::from(size.width),
            f64::from(size.height),
        )));
    }

    fn request_redraw(&self) {
        if !self.dirty.replace(true) {
            let _ = self.events.try_send(HostEvent::Redraw);
        }
    }

    fn update_window_properties(&self, properties: WindowProperties<'_>) {
        let _ = self.events.try_send(HostEvent::Title(format!(
            "{}{}",
            properties.title(),
            self.title_suffix
        )));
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
        if events.capacity().is_some() {
            return Err("The Slint viewer requires an unbounded event channel.".into());
        }
        let title_suffix = title_suffix.into();
        let viewer = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| Self {
            window: slint::Window::new(weak.clone()),
            renderer,
            events,
            dirty: Cell::new(false),
            visible: Cell::new(false),
            size: Cell::new(slint::PhysicalSize::new(1, 1)),
            scale: Cell::new(1.),
            pointer: Cell::new(slint::LogicalPosition::default()),
            title_suffix,
        });
        slint_platform::set_platform(Box::new(NativePlatform {
            viewer: viewer.clone(),
            created: Cell::new(false),
        }))?;
        Ok(viewer)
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
        if self.scale.replace(scale) != scale {
            self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
            });
        }
        let physical = logical.to_physical(scale);
        if self.size.replace(physical) != physical {
            self.window
                .dispatch_event(WindowEvent::Resized { size: logical });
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
            HostEvent::Input(event) => {
                if let WindowEvent::PointerMoved { position } = &event {
                    self.pointer.set(*position);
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
            #[cfg(windows)]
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
    platform::connect_size_events(&window.borrow(), &sender)?;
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
