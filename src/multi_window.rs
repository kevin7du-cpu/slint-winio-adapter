//! Winio-backed Slint platform for applications with independent windows.
use crate::viewer::Proxy;
use crate::{
    Bindings, Graphics, HostEvent, Node, Result, Viewer, native, platform, rendering, repaint,
    widget_layout::WidgetLayout,
};
use async_channel::Receiver;
use futures_util::{FutureExt, StreamExt, future::LocalBoxFuture, stream::FuturesUnordered};
use slint::ComponentHandle;
use slint::platform::{
    self as slint_platform, EventLoopProxy, Platform, WindowAdapter, WindowEvent,
};
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};
use winio::primitive::{Layoutable, Point, Rect, Size};

trait MountedControls {
    fn layout(&self, width: f64) -> Result<f64>;
    fn wait(&self) -> LocalBoxFuture<'_, WindowMessage>;
    fn dispatch(&self, id: &str) -> Result<()>;
    fn native_enabled(&self) -> bool;
}

struct Mounted<U: ComponentHandle> {
    ui: slint::Weak<U>,
    bindings: Bindings<U>,
    root: RefCell<Node>,
    enabled: fn(&U) -> bool,
}

impl<U: ComponentHandle + 'static> MountedControls for Mounted<U> {
    fn layout(&self, width: f64) -> Result<f64> {
        let Some(ui) = self.ui.upgrade() else {
            return Ok(0.);
        };
        let enabled = (self.enabled)(&ui);
        self.bindings.sync(&ui, enabled)?;
        let mut root = self.root.borrow_mut();
        root.set_native_host_enabled(enabled)?;
        let height = root.preferred_size()?.height;
        root.set_rect(Rect::new(
            Point::new(8., 8.),
            Size::new((width - 16.).max(1.), height),
        ))?;
        Ok(height + 16.)
    }

    fn wait(&self) -> LocalBoxFuture<'_, WindowMessage> {
        let root = self.root.borrow().clone();
        async move {
            futures_util::select! {
                id = self.bindings.wait_event().fuse() => WindowMessage::Control(id),
                widget = root.wait_native_change().fuse() => WindowMessage::NativeChange(widget),
            }
        }
        .boxed_local()
    }

    fn dispatch(&self, id: &str) -> Result<()> {
        if let Some(ui) = self.ui.upgrade() {
            self.bindings.handle(&ui, id)?;
        }
        Ok(())
    }

    fn native_enabled(&self) -> bool {
        self.ui.upgrade().is_some_and(|ui| (self.enabled)(&ui))
    }
}

type BuildPanel<U> = fn(i32, &U, &Bindings<U>) -> Result<Option<Node>>;

struct Switching<U: ComponentHandle> {
    ui: slint::Weak<U>,
    window: Rc<RefCell<native::Window>>,
    scope: &'static str,
    enabled: fn(&U) -> bool,
    selected: fn(&U) -> i32,
    build: BuildPanel<U>,
    index: Cell<Option<i32>>,
    mounted: RefCell<Option<Rc<Mounted<U>>>>,
}

impl<U: ComponentHandle + 'static> Switching<U> {
    fn current(&self) -> Option<Rc<Mounted<U>>> {
        let ui = self.ui.upgrade()?;
        (self.index.get() == Some((self.selected)(&ui)))
            .then(|| self.mounted.borrow().clone())
            .flatten()
    }
}

impl<U: ComponentHandle + 'static> MountedControls for Switching<U> {
    fn layout(&self, width: f64) -> Result<f64> {
        let Some(ui) = self.ui.upgrade() else {
            return Ok(0.);
        };
        let index = (self.selected)(&ui);
        if self.index.get() != Some(index) {
            // Removing the former panel also retires its input receivers.
            if let Some(previous) = self.mounted.take() {
                previous.root.borrow().set_visible(false)?;
            }
            let bindings = Bindings::new(self.window.clone(), self.scope);
            if let Some(root) = (self.build)(index, &ui, &bindings)? {
                bindings.finish()?;
                self.mounted.replace(Some(Rc::new(Mounted {
                    ui: self.ui.clone(),
                    bindings,
                    root: RefCell::new(root),
                    enabled: self.enabled,
                })));
            }
            self.index.set(Some(index));
        }
        match self.current() {
            Some(panel) => panel.layout(width),
            None => Ok(0.),
        }
    }

    fn wait(&self) -> LocalBoxFuture<'_, WindowMessage> {
        let panel = self.current();
        async move {
            match panel {
                Some(panel) => panel.wait().await,
                None => std::future::pending().await,
            }
        }.boxed_local()
    }

    fn dispatch(&self, id: &str) -> Result<()> {
        if let Some(panel) = self.current() {
            panel.dispatch(id)?;
        }
        Ok(())
    }

    fn native_enabled(&self) -> bool {
        self.current().is_some_and(|panel| panel.native_enabled())
    }
}

enum WindowMessage {
    Platform(HostEvent),
    Control(&'static str),
    NativeChange(Rc<dyn WidgetLayout>),
}

struct HostedWindow {
    viewer: Rc<Viewer>,
    #[cfg(target_os = "macos")]
    keyboard_toolbar: RefCell<Option<platform::KeyboardToolbar>>,
    #[cfg(any(windows, target_os = "macos"))]
    _canvas_events: platform::CanvasEvents,
    surface: RefCell<rendering::Surface>,
    events: Receiver<HostEvent>,
    #[cfg(target_os = "macos")]
    _size_events: platform::WindowEvents,
    retry: RefCell<repaint::Retry>,
    presented: Cell<bool>,
    controls: RefCell<Option<Rc<dyn MountedControls>>>,
    owner: RefCell<Weak<HostedWindow>>,
    modal_children: Cell<usize>,
    input_blocked: Cell<bool>,
    holds_modal: Cell<bool>,
    // The surface must be dropped before its Winio window.
    native: Rc<RefCell<native::Window>>,
}

impl HostedWindow {
    fn new(graphics: Graphics) -> Result<Rc<Self>> {
        let window = native::Window::new()?;
        platform::configure_main(&window, None)?;
        let (surface, renderer) = pollster::block_on(rendering::Surface::new(&window, graphics))?;
        let (sender, events) = async_channel::unbounded();
        #[cfg(target_os = "macos")]
        let _size_events = platform::connect_size_events(&window, &sender)?;
        #[cfg(not(target_os = "macos"))]
        platform::connect_size_events(&window, &sender)?;
        #[cfg(any(windows, target_os = "macos"))]
        let _canvas_events = platform::connect_canvas(&surface.canvas, &window, &sender)?;
        #[cfg(target_os = "linux")]
        platform::connect_canvas(&surface.canvas, &window, &sender)?;
        let native = Rc::new(RefCell::new(window));
        let hosted = Rc::new(Self {
            viewer: Viewer::new(renderer, sender, String::new(), true, Some(native.clone()))?,
            surface: RefCell::new(surface),
            events,
            #[cfg(target_os = "macos")]
            _size_events,
            #[cfg(any(windows, target_os = "macos"))]
            _canvas_events,
            #[cfg(target_os = "macos")]
            keyboard_toolbar: RefCell::new(None),
            retry: RefCell::default(),
            presented: Cell::new(false),
            controls: RefCell::default(),
            owner: RefCell::default(),
            modal_children: Cell::new(0),
            input_blocked: Cell::new(false),
            holds_modal: Cell::new(false),
            native,
        });
        let weak = Rc::downgrade(&hosted);
        hosted.viewer.set_visibility_hook(move |visible| {
            weak.upgrade()
                .ok_or("The native window has closed")?
                .set_visible(visible)
        });
        Ok(hosted)
    }

    fn set_visible(&self, visible: bool) -> Result<()> {
        if visible {
            if let Some(size) = self.viewer.take_initial_client_size() {
                platform::set_client_size(&mut self.native.borrow_mut(), size)?;
            }
            self.set_owner_modal(true)?;
            if let Err(error) = self.native.borrow_mut().set_visible(true) {
                self.set_owner_modal(false)?;
                return Err(error.into());
            }
            self.presented.set(false);
            *self.retry.borrow_mut() = repaint::Retry::default();
        } else {
            self.native.borrow_mut().set_visible(false)?;
            self.set_owner_modal(false)?;
        }
        Ok(())
    }

    fn set_owner_modal(&self, modal: bool) -> Result<()> {
        if self.holds_modal.get() == modal {
            return Ok(());
        }
        let Some(owner) = self.owner.borrow().upgrade() else {
            return Ok(());
        };
        let active = owner.modal_children.get();
        let next = if modal {
            active + 1
        } else {
            active.saturating_sub(1)
        };
        if !owner.input_blocked.get() && (active == 0) != (next == 0) {
            platform::set_modal(&owner.native.borrow(), next != 0)?;
        }
        owner.modal_children.set(next);
        self.holds_modal.set(modal);
        Ok(())
    }

    #[expect(
        clippy::await_holding_refcell_ref,
        reason = "The native waits borrow the window and canvas. The UI loop drops these futures before dispatching callbacks or updating windows."
    )]
    async fn event(&self) -> Result<WindowMessage> {
        let window = self.native.borrow();
        let surface = self.surface.borrow();
        let controls = self.controls.borrow().clone();
        let control = async {
            match controls {
                Some(controls) => controls.wait().await,
                None => std::future::pending().await,
            }
        };
        let event = futures_util::select! {
            event = self.events.recv().fuse() => event?,
            _ = window.wait_close().fuse() => HostEvent::Input(WindowEvent::CloseRequested),
            _ = window.wait_size().fuse() => HostEvent::Resize,
            event = platform::canvas_event(&surface.canvas, self.viewer.pointer()).fuse() => event,
            message = control.fuse() => return Ok(message),
        };
        Ok(WindowMessage::Platform(event))
    }

    fn frame(&self, now: Instant) -> Result<Option<Duration>> {
        if !self.viewer.visible() {
            return Ok(None);
        }
        let mut surface = self.surface.borrow_mut();
        let mut retry = self.retry.borrow_mut();
        let (size, scale, visible) = {
            let window = self.native.borrow();
            (
                window.client_size()?,
                platform::scale(&window),
                window.is_visible()?,
            )
        };
        if !visible || size.width < 1. || size.height < 1. {
            // The native window can still be getting its client area after show.
            return Ok(self.retry_first_frame(&mut retry, now));
        }
        let top = match self.controls.borrow().as_ref() {
            Some(controls) => controls.layout(size.width)?,
            None => 0.,
        };
        let canvas_height = size.height - top;
        if canvas_height < 1. {
            return Ok(self.retry_first_frame(&mut retry, now));
        }
        self.viewer.layout(
            &mut surface.canvas,
            Rect::new(Point::new(0., top), Size::new(size.width, canvas_height)),
            scale,
        )?;
        let animating = self.viewer.window().has_active_animations();
        if (!self.presented.get() || self.viewer.dirty() || animating) && retry.ready(now) {
            let presented = self.viewer.render(&mut surface)?;
            retry.record(presented, now);
            if presented {
                self.presented.set(true);
            }
        }
        Ok(retry
            .delay(now)
            .or_else(|| animating.then_some(Duration::from_millis(16))))
    }

    fn retry_first_frame(&self, retry: &mut repaint::Retry, now: Instant) -> Option<Duration> {
        if self.presented.get() {
            return None;
        }
        if retry.ready(now) {
            retry.record(false, now);
        }
        retry.delay(now)
    }
}

impl Drop for HostedWindow {
    fn drop(&mut self) {
        let _ = self.set_owner_modal(false);
    }
}

struct Host {
    graphics: Graphics,
    app_events: Receiver<HostEvent>,
    proxy: async_channel::Sender<HostEvent>,
    windows: RefCell<Vec<Rc<HostedWindow>>>,
    running: Cell<bool>,
}

/// The active Winio event loop and the Slint windows it owns.
#[derive(Clone)]
pub struct Session(Rc<Host>);

impl Session {
    fn hosted(&self, target: &slint::Window) -> Option<Rc<HostedWindow>> {
        self.0
            .windows
            .borrow()
            .iter()
            .find(|window| std::ptr::eq(window.viewer.window(), target))
            .cloned()
    }

    /// Attach a secondary native window to its owner.
    pub fn set_owner(&self, child: &slint::Window, owner: &slint::Window) -> Result<()> {
        let child = self
            .hosted(child)
            .ok_or("The native host does not own the child window")?;
        let owner = self
            .hosted(owner)
            .ok_or("The native host does not own the parent window")?;
        if Rc::ptr_eq(&child, &owner) || child.viewer.visible() {
            return Err("Set the owner before showing a secondary window".into());
        }
        platform::configure_dialog(&child.native.borrow(), &owner.native.borrow())?;
        child.owner.replace(Rc::downgrade(&owner));
        Ok(())
    }

    /// Mount a measured native toolbar, wired to the same component as the viewer.
    pub fn mount<U: ComponentHandle + 'static>(
        &self,
        ui: &U,
        scope: &'static str,
        enabled: fn(&U) -> bool,
        build: impl FnOnce(&Bindings<U>) -> Node,
    ) -> Result<()> {
        let window = self
            .hosted(ui.window())
            .ok_or("The native host does not own this window")?;
        let mut controls = window.controls.borrow_mut();
        if controls.is_some() {
            return Err("This native window already has a toolbar".into());
        }
        let bindings = Bindings::new(window.native.clone(), scope);
        let root = build(&bindings);
        bindings.finish()?;
        // AppKit can resize the superview while the toolbar's logical rectangles
        // stay the same. Keep the native widgets on the same top margin.
        #[cfg(target_os = "macos")]
        root.anchor_native_toolbar();
        *controls = Some(Rc::new(Mounted {
            ui: ui.as_weak(),
            bindings,
            root: RefCell::new(root),
            enabled,
        }));
        window.viewer.request_redraw();
        Ok(())
    }

    /// Mount the measured native controls for the current page. Switching pages
    /// releases the former controls and their pending events.
    pub fn mount_forms<U: ComponentHandle + 'static>(
        &self,
        ui: &U,
        scope: &'static str,
        enabled: fn(&U) -> bool,
        selected: fn(&U) -> i32,
        build: BuildPanel<U>,
    ) -> Result<()> {
        let window = self.hosted(ui.window()).ok_or("The native host does not own this window")?;
        let mut controls = window.controls.borrow_mut();
        if controls.is_some() {
            return Err("This native window already has controls".into());
        }
        platform::style_form_window(&window.native.borrow());
        *controls = Some(Rc::new(Switching {
            ui: ui.as_weak(),
            window: window.native.clone(),
            scope,
            enabled,
            selected,
            build,
            index: Cell::new(None),
            mounted: RefCell::new(None),
        }));
        window.viewer.request_redraw();
        Ok(())
    }

    /// Apply the application's modal policy without releasing an owned modal.
    pub fn set_input_enabled(&self, target: &slint::Window, enabled: bool) -> Result<()> {
        let window = self.hosted(target).ok_or("The native host does not own this window")?;
        let requested = !enabled;
        if window.input_blocked.get() != requested {
            if window.modal_children.get() == 0 {
                platform::set_modal(&window.native.borrow(), requested)?;
            }
            window.input_blocked.set(requested);
        }
        Ok(())
    }

    /// Return unzoomed DPI and physical canvas dimensions.
    pub fn canvas_metrics(&self, target: &slint::Window) -> Option<(f64, u32, u32)> {
        self.hosted(target).map(|window| window.viewer.canvas_metrics())
    }

    pub fn set_canvas_zoom(&self, target: &slint::Window, multiplier: f32) {
        if let Some(window) = self.hosted(target) {
            window.viewer.set_zoom(multiplier);
        }
    }

    /// Give the visible hosted window native keyboard focus.
    pub fn focus(&self, target: &slint::Window) -> Result<()> {
        let window = self.hosted(target).ok_or("The native host does not own this window")?;
        platform::focus_window(&window.native.borrow());
        Ok(())
    }

    /// Connect the native toolbar to the host application's pane cycle.
    /// The callback receives whether the event was reversed and whether it came from the toolbar.
    #[cfg(target_os = "macos")]
    pub fn connect_keyboard_toolbar(
        &self,
        target: &slint::Window,
        buttons: &[Node],
        cycle: impl Fn(bool, bool) + 'static,
    ) -> Result<()> {
        let window = self.hosted(target).ok_or("The native host does not own this window")?;
        let toolbar = platform::KeyboardToolbar::new(&window.surface.borrow().canvas, buttons, cycle)?;
        window.keyboard_toolbar.replace(Some(toolbar));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn focus_keyboard_toolbar(&self, target: &slint::Window, reverse: bool) -> bool {
        self.hosted(target).is_some_and(|window| {
            window.keyboard_toolbar.borrow().as_ref().is_some_and(|toolbar| toolbar.focus(reverse))
        })
    }

    /// Open a modal GTK folder chooser without blocking the GUI loop.
    #[cfg(target_os = "linux")]
    pub fn select_folder(
        &self,
        target: &slint::Window,
        title: String,
        initial: std::path::PathBuf,
    ) -> Result<impl Future<Output = Result<Option<std::path::PathBuf>>> + use<>> {
        let window = self.hosted(target).ok_or("The native host does not own the picker window")?;
        let picker = platform::select_folder(&window.native.borrow(), title, initial);
        Ok(picker)
    }

    /// Present a three-action GTK confirmation owned by the specified Slint window.
    #[cfg(target_os = "linux")]
    pub fn choose_action(
        &self,
        target: &slint::Window,
        title: String,
        detail: String,
        labels: [&'static str; 3],
    ) -> Result<impl Future<Output = Result<Option<usize>>> + use<>> {
        let window = self.hosted(target).ok_or("The native host does not own this dialog window")?;
        let choice = platform::choose_action(&window.native.borrow(), title, detail, labels);
        Ok(choice)
    }

    /// Whether this window has presented at least one frame on its native surface.
    pub fn has_presented(&self, target: &slint::Window) -> bool {
        self.hosted(target)
            .is_some_and(|window| window.presented.get())
    }

    /// Capture the rendered Slint content of a visible native-hosted window.
    pub fn snapshot(&self, target: &slint::Window, path: &std::path::Path) -> Result<()> {
        let window = self
            .hosted(target)
            .ok_or("The native host does not own this window")?;
        if !window.presented.get() || !window.viewer.visible() {
            return Err("The native window has not presented a visible frame".into());
        }
        window.viewer.snapshot(&window.surface.borrow(), path)
    }

    /// Capture the owned client area on AppKit and the Slint canvas on Win32/GTK.
    /// The boolean indicates whether the native client controls are included.
    pub fn snapshot_pixels(&self, target: &slint::Window) -> Result<(image::RgbaImage, bool)> {
        let window = self
            .hosted(target)
            .ok_or("The native host does not own this window")?;
        if !window.presented.get() || !window.viewer.visible() || !window.native.borrow().is_visible()? {
            return Err("The native window has no visible presented frame".into());
        }
        let surface = window.surface.borrow();
        let pixels = window.viewer.snapshot_pixels(&surface)?;
        #[cfg(target_os = "macos")]
        {
            let contents = platform::capture_client(&window.native.borrow(), &surface.canvas, pixels)?;
            Ok((contents, true))
        }
        #[cfg(not(target_os = "macos"))]
        Ok((pixels, false))
    }

    /// Drive Slint events until the application quits or its last visible window closes.
    pub async fn wait(&self) -> Result<()> {
        if self.0.running.replace(true) {
            return Err("The Native Automatic event loop is already running".into());
        }
        let result = self.0.run().await;
        self.0.running.set(false);
        result
    }
}

impl Host {
    async fn run(&self) -> Result<()> {
        loop {
            slint_platform::update_timers_and_animations();
            let windows = {
                let mut windows = self.windows.borrow_mut();
                windows.retain(|window| Rc::strong_count(&window.viewer) > 1);
                windows.clone()
            };
            let now = Instant::now();
            let mut delay = slint_platform::duration_until_next_timer_update();
            for window in &windows {
                delay = delay.into_iter().chain(window.frame(now)?).min();
            }
            enum Event<'a> {
                App(HostEvent),
                Window(&'a HostedWindow, WindowMessage),
                Tick,
            }
            let event = {
                let window_event = async {
                    let mut pending = windows
                        .iter()
                        .map(|window| async move { (window, window.event().await) })
                        .collect::<FuturesUnordered<_>>();
                    match pending.next().await {
                        Some((window, event)) => {
                            Ok::<_, Box<dyn std::error::Error>>((window, event?))
                        }
                        None => std::future::pending().await,
                    }
                };
                futures_util::select! {
                    event = self.app_events.recv().fuse() => Event::App(event?),
                    event = window_event.fuse() => { let (window, event) = event?; Event::Window(window, event) },
                    tick = platform::wait_timer(delay).fuse() => { tick?; Event::Tick },
                }
            };
            match event {
                Event::App(HostEvent::Quit) => return Ok(()),
                Event::App(HostEvent::Invoke(callback)) => callback(),
                Event::Window(window, WindowMessage::Platform(event)) => {
                    // Hiding a secondary window does not quit the application.
                    window.viewer.dispatch(event, &window.native)?;
                }
                Event::Window(window, WindowMessage::Control(id)) => {
                    let controls = window.controls.borrow().clone();
                    if let Some(controls) = controls {
                        controls.dispatch(id)?;
                    }
                }
                Event::Window(window, WindowMessage::NativeChange(widget)) => {
                    let controls = window.controls.borrow().clone();
                    if controls.is_some_and(|mounted| mounted.native_enabled()) {
                        widget.publish_change()?;
                    }
                }
                _ => {}
            }
        }
    }
}

impl Platform for Session {
    fn create_window_adapter(
        &self,
    ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let window = HostedWindow::new(self.0.graphics).map_err(|error| error.to_string())?;
        let viewer = window.viewer.clone();
        self.0.windows.borrow_mut().push(window);
        Ok(viewer)
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.0.proxy.clone())))
    }
}

/// Run a Slint application on the GUI thread inside Winio's platform context.
pub fn run<F, T>(
    application_id: &str,
    graphics: Graphics,
    start: impl FnOnce(Session) -> F,
) -> Result<T>
where
    F: Future<Output = Result<T>>,
{
    let app = winio::ui::App::builder().name(application_id).build()?;
    let (proxy, app_events) = async_channel::unbounded();
    let session = Session(Rc::new(Host {
        graphics,
        proxy,
        app_events,
        windows: RefCell::default(),
        running: Cell::new(false),
    }));
    slint_platform::set_platform(Box::new(session.clone()))?;
    app.block_on(platform::drive(async move {
        let result = start(session.clone()).await;
        session.0.windows.borrow_mut().clear();
        session.0.proxy.close();
        result
    }))
}
