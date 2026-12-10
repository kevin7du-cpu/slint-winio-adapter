//! AppKit window and input integration for the Winio-backed Slint surface.
use super::super::{HostEvent, Result, layout::Node, native, rendering::Canvas};
use async_channel::Sender;
use futures_util::{FutureExt, select};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::AnyObject, sel};
use objc2_app_kit::{
    NSAccessibility, NSAutoresizingMaskOptions, NSButton, NSEvent, NSEventMask, NSEventModifierFlags,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindowDidBecomeKeyNotification,
    NSWindowDidChangeBackingPropertiesNotification, NSWindowDidResignKeyNotification,
    NSWindowOrderingMode,
};
use objc2_foundation::{
    MainThreadMarker, NSNotification, NSNotificationCenter, NSObject, NSSize, NSString,
};
use slint::{
    LogicalPosition, SharedString,
    platform::{Key, PointerEventButton, WindowEvent},
};
use std::{future::Future, ptr::NonNull, time::Duration};
use winio::{
    handle::{AsWidget, AsWindow},
    primitive::{KeyCode, MouseButton, Size},
};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PaperDeskAppKitEventObserver"]
    #[ivars = Sender<HostEvent>]
    struct EventObserver;

    impl EventObserver {
        #[unsafe(method(paperDeskBackingChanged:))]
        fn backing_changed(&self, _notification: &NSNotification) {
            let _ = self.ivars().try_send(HostEvent::Resize);
        }

        #[unsafe(method(paperDeskBecameKey:))]
        fn became_key(&self, _notification: &NSNotification) {
            let _ = self
                .ivars()
                .try_send(HostEvent::Input(WindowEvent::WindowActiveChanged(true)));
        }

        #[unsafe(method(paperDeskResignedKey:))]
        fn resigned_key(&self, _notification: &NSNotification) {
            let _ = self
                .ivars()
                .try_send(HostEvent::Input(WindowEvent::WindowActiveChanged(false)));
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            // AppKit sends both tracking selectors. Canvas motion reports pointer position.
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            let _ = self
                .ivars()
                .try_send(HostEvent::Input(WindowEvent::PointerExited));
        }
    }
);

impl EventObserver {
    fn new(mtm: MainThreadMarker, events: &Sender<HostEvent>) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(events.clone());
        // NSObject initialization has no custom state beyond the initialized sender.
        unsafe { msg_send![super(this), init] }
    }
}

/// Keeps notifications active only while the host owns this window.
pub struct WindowEvents {
    center: Retained<NSNotificationCenter>,
    observer: Retained<EventObserver>,
}

impl Drop for WindowEvents {
    fn drop(&mut self) {
        // This observer is registered and removed on AppKit's main thread.
        unsafe { self.center.removeObserver(&self.observer) };
    }
}

/// Attaches AppKit pointer-exit tracking to the embedded view's lifetime.
pub struct CanvasEvents {
    view: Retained<NSView>,
    tracking: Retained<NSTrackingArea>,
    _observer: Retained<EventObserver>,
}

impl Drop for CanvasEvents {
    fn drop(&mut self) {
        self.view.removeTrackingArea(&self.tracking);
    }
}

pub async fn drive<F: Future>(future: F) -> F::Output {
    future.await
}

pub fn configure_main(window: &native::Window, minimum: Option<Size>) -> Result<()> {
    style_form_window(window);
    if let Some(size) = minimum {
        set_dialog_minimum(window, size)?;
    }
    Ok(())
}

pub fn style_form_window(window: &native::Window) {
    let handle = window.as_window();
    let window = handle.as_app_kit();
    window.setAutorecalculatesKeyViewLoop(true);
}

fn apply_top_anchor(parent: &NSView, view: &NSView) {
    // Authored positions measure from the top. Keep that margin fixed even
    // when AppKit resizes the content view before the next adapter layout.
    let bottom_margin = if parent.isFlipped() {
        NSAutoresizingMaskOptions::ViewMaxYMargin
    } else {
        NSAutoresizingMaskOptions::ViewMinYMargin
    };
    view.setAutoresizingMask(bottom_margin | NSAutoresizingMaskOptions::ViewMaxXMargin);
}

pub(crate) fn add_top_anchored_view(parent: &NSView, view: &NSView) {
    apply_top_anchor(parent, view);
    parent.addSubview(view);
}

pub(crate) fn anchor_toolbar_view(view: &NSView) {
    // The installed view and its hierarchy belong to the AppKit thread.
    if let Some(parent) = unsafe { view.superview() } {
        apply_top_anchor(&parent, view);
    }
}

pub fn connect_size_events(
    window: &native::Window,
    events: &Sender<HostEvent>,
) -> Result<WindowEvents> {
    let handle = window.as_window();
    let window = handle.as_app_kit();
    let observer = EventObserver::new(window.mtm(), events);
    let center = NSNotificationCenter::defaultCenter();
    // Resize itself comes through Winio's wait_size. The backing scale can change
    // while the logical size stays constant when a window crosses displays.
    unsafe {
        for (name, selector) in [
            (
                NSWindowDidChangeBackingPropertiesNotification,
                sel!(paperDeskBackingChanged:),
            ),
            (NSWindowDidBecomeKeyNotification, sel!(paperDeskBecameKey:)),
            (
                NSWindowDidResignKeyNotification,
                sel!(paperDeskResignedKey:),
            ),
        ] {
            center.addObserver_selector_name_object(&observer, selector, Some(name), Some(window));
        }
    }
    Ok(WindowEvents { center, observer })
}

pub fn set_dialog_minimum(window: &native::Window, size: Size) -> Result<()> {
    window
        .as_window()
        .as_app_kit()
        .setContentMinSize(NSSize::new(size.width, size.height));
    Ok(())
}

pub fn configure_button_icon(_button: &native::Button) -> Result<()> {
    // Keep Winio's normal AppKit image position and native button sizing.
    Ok(())
}

pub fn configure_dialog(window: &native::Window, parent: &native::Window) -> Result<()> {
    let child = window.as_window();
    let parent = parent.as_window();
    let child = child.as_app_kit();
    let parent = parent.as_app_kit();
    if Retained::as_ptr(child) == Retained::as_ptr(parent) {
        return Err("A native window cannot own itself".into());
    }
    if let Some(previous) = child.parentWindow() {
        if Retained::as_ptr(&previous) == Retained::as_ptr(parent) {
            return Ok(());
        }
        previous.removeChildWindow(child);
    }
    // Both native window wrappers are live and exclusively accessed on the AppKit thread.
    unsafe { parent.addChildWindow_ordered(child, NSWindowOrderingMode::Above) };
    Ok(())
}

pub fn configure_dialog_keys(
    _window: &native::Window,
    primary: &Node,
    cancel: &Node,
) -> Result<()> {
    for (node, key) in [(primary, "\r"), (cancel, "\u{1b}")] {
        let button = node
            .control()?
            .borrow()
            .appkit_view()
            .downcast::<NSButton>()
            .map_err(|_| "Expected a native AppKit dialog button")?;
        button.setKeyEquivalent(&NSString::from_str(key));
        button.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
    }
    Ok(())
}

pub(crate) fn focus_window(window: &native::Window) {
    let handle = window.as_window();
    let window = handle.as_app_kit();
    if window.isMiniaturized() {
        window.deminiaturize(None);
    }
    window.makeKeyAndOrderFront(None);
}
pub fn set_modal(parent: &mut native::Window, on: bool) -> Result<()> {
    let handle = parent.as_window();
    let parent = handle.as_app_kit();
    parent.setIgnoresMouseEvents(on);
    if on {
        if let Some(child) = parent
            .childWindows()
            .and_then(|children| children.lastObject())
        {
            child.makeKeyWindow();
        }
    } else if parent.isVisible() {
        parent.makeKeyAndOrderFront(None);
    }
    Ok(())
}

pub fn style_control(node: &Node, id: &str, _scope: &str) -> Result<()> {
    let control = node.control()?;
    let view = control.borrow().appkit_view();
    view.setAccessibilityIdentifier(Some(&NSString::from_str(id)));
    Ok(())
}

pub fn scale(window: &native::Window) -> f32 {
    window.as_window().as_app_kit().backingScaleFactor() as f32
}

pub fn set_client_size(window: &mut native::Window, size: Size) -> Result<()> {
    window
        .as_window()
        .as_app_kit()
        .setContentSize(NSSize::new(size.width, size.height));
    Ok(())
}

fn canvas_view(canvas: &Canvas) -> Retained<NSView> {
    match canvas {
        Canvas::Gpu(view) => view.as_widget().as_app_kit().clone(),
        Canvas::Software(view) => view.as_widget().as_app_kit().clone(),
    }
}

/// Composite the owned content view's direct subviews in their actual z-order.
/// The hosted Slint surface supplies its own pixels, including for Metal.
pub(crate) fn capture_client(
    window: &native::Window,
    canvas: &Canvas,
    scene: image::RgbaImage,
) -> Result<image::RgbaImage> {
    use objc2_app_kit::NSColorSpace;

    let handle = window.as_window();
    let window = handle.as_app_kit();
    if window.isMiniaturized() || !window.isVisible() {
        return Err("AppKit window has no fresh visible contents".into());
    }
    let parent = window.contentView().ok_or("AppKit window has no content view")?;
    let canvas = canvas_view(canvas);
    let bounds = parent.bounds();
    let scale = window.backingScaleFactor();
    let dimensions = |width: f64, height: f64| -> Result<(u32, u32)> {
        let width = (scale * width).round();
        let height = (scale * height).round();
        if !(1. ..=16_384.).contains(&width)
            || !(1. ..=16_384.).contains(&height)
            || width * height > 64. * 1024. * 1024.
        {
            return Err("AppKit capture dimensions exceed the supported bound".into());
        }
        Ok((width as u32, height as u32))
    };
    let (width, height) = dimensions(bounds.size.width, bounds.size.height)?;
    let color = window
        .backgroundColor()
        .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
        .ok_or("AppKit window background could not be represented in RGB")?;
    let channel = |value: f64| (value.clamp(0., 1.) * 255.).round() as u8;
    let mut frame = image::RgbaImage::from_pixel(
        width,
        height,
        image::Rgba([
            channel(color.redComponent()),
            channel(color.greenComponent()),
            channel(color.blueComponent()),
            255,
        ]),
    );
    let mut included_scene = false;
    for view in parent.subviews().iter() {
        let rect = view.frame();
        if view.isHidden() || rect.size.width <= 0. || rect.size.height <= 0. {
            continue;
        }
        let x = ((rect.origin.x - bounds.origin.x) * scale).round() as i64;
        let top = if parent.isFlipped() {
            rect.origin.y - bounds.origin.y
        } else {
            bounds.origin.y + bounds.size.height - rect.origin.y - rect.size.height
        };
        let y = (top * scale).round() as i64;
        let (view_width, view_height) = dimensions(rect.size.width, rect.size.height)?;
        if std::ptr::eq(&*view, &*canvas) {
            if scene.width().abs_diff(view_width) > 1 || scene.height().abs_diff(view_height) > 1 {
                return Err("AppKit canvas is still settling after a resize; retry capture".into());
            }
            image::imageops::overlay(&mut frame, &scene, x, y);
            included_scene = true;
        } else {
            let pixels = capture_native_view(&view, view_width, view_height)?;
            image::imageops::overlay(&mut frame, &pixels, x, y);
        }
    }
    if !included_scene {
        return Err("AppKit canvas is absent from the current window capture".into());
    }
    Ok(frame)
}

fn capture_native_view(view: &NSView, width: u32, height: u32) -> Result<image::RgbaImage> {
    use objc2::AnyThread;
    use objc2_app_kit::{NSBitmapFormat, NSBitmapImageRep, NSDeviceRGBColorSpace};

    let stride = width as usize * 4;
    let count = stride * height as usize;
    // AppKit's cache requires premultiplied RGBA. A straight-alpha bitmap is left blank.
    // SAFETY: null planes ask AppKit to allocate this bounded, interleaved RGBA bitmap.
    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            width as isize,
            height as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            NSBitmapFormat::empty(),
            stride as isize,
            32,
        )
    }
    .ok_or("AppKit could not allocate a view capture")?;
    bitmap.setSize(view.bounds().size);
    let data = bitmap.bitmapData();
    if data.is_null() || bitmap.bytesPerRow() != stride as isize {
        return Err("AppKit returned an unexpected view bitmap layout".into());
    }
    // SAFETY: AppKit owns the verified bitmap allocation while bitmap is retained.
    unsafe { std::ptr::write_bytes(data, 0, count) };
    view.cacheDisplayInRect_toBitmapImageRep(view.bounds(), &bitmap);
    // SAFETY: the retained bitmap owns count initialized bytes with the requested stride.
    let mut pixels = unsafe { std::slice::from_raw_parts(data, count) }.to_vec();
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if (1..255).contains(&alpha) {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(width, height, pixels)
        .ok_or_else(|| "Invalid AppKit view image".into())
}

pub struct KeyboardToolbar {
    buttons: Vec<Retained<NSButton>>,
    monitor: Retained<AnyObject>,
}

impl KeyboardToolbar {
    pub fn new(
        canvas: &Canvas,
        nodes: &[Node],
        cycle: impl Fn(bool, bool) + 'static,
    ) -> Result<Self> {
        let buttons = nodes
            .iter()
            .map(|node| {
                node.control()?
                    .borrow()
                    .appkit_view()
                    .downcast::<NSButton>()
                    .map_err(|_| "The keyboard toolbar expects native buttons".into())
            })
            .collect::<Result<Vec<_>>>()?;
        let watched = buttons.clone();
        let canvas = canvas_view(canvas);
        let handler = block2::RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit provides a live event for the entire local monitor call.
            let key = unsafe { event.as_ref() };
            let flags = key.modifierFlags();
            // macOS virtual key code for F6. Leave Control+F6 to the system.
            if key.keyCode() != 0x61
                || flags.intersects(NSEventModifierFlags::Control
                    | NSEventModifierFlags::Option | NSEventModifierFlags::Command)
            {
                return event.as_ptr();
            }
            let Some(window) = canvas.window().filter(|window| window.isKeyWindow()) else {
                return event.as_ptr();
            };
            if key.window(canvas.mtm()).as_ref().is_some_and(|target| {
                Retained::as_ptr(target) != Retained::as_ptr(&window)
            }) {
                return event.as_ptr();
            }
            let Some(focused) = window.firstResponder() else { return event.as_ptr() };
            let focused = Retained::as_ptr(&focused).cast::<()>();
            let on_canvas = focused == Retained::as_ptr(&canvas).cast::<()>();
            let on_toolbar = watched.iter().any(|button| focused == Retained::as_ptr(button).cast::<()>());
            if !on_canvas && !on_toolbar {
                return event.as_ptr();
            }
            if !key.isARepeat()
                && (on_canvas || (canvas.acceptsFirstResponder() && window.makeFirstResponder(Some(&canvas))))
            {
                cycle(flags.contains(NSEventModifierFlags::Shift), on_toolbar);
            }
            std::ptr::null_mut()
        });
        // SAFETY: The block returns either AppKit's input event or null to consume it.
        let monitor = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
        }.ok_or("AppKit could not register the keyboard toolbar")?;
        Ok(Self { buttons, monitor })
    }

    pub fn focus(&self, reverse: bool) -> bool {
        let focus = |button: &Retained<NSButton>| {
            button.isEnabled() && !button.isHidden() && button.acceptsFirstResponder()
                && button.window().is_some_and(|window| {
                    window.isKeyWindow()
                        && window.makeFirstResponder(Some(button))
                        && window.firstResponder().is_some_and(|focused| {
                            Retained::as_ptr(&focused).cast::<()>() == Retained::as_ptr(button).cast::<()>()
                        })
                })
        };
        if reverse {
            self.buttons.iter().rev().any(focus)
        } else {
            self.buttons.iter().any(focus)
        }
    }
}

impl Drop for KeyboardToolbar {
    fn drop(&mut self) {
        // SAFETY: The token came from addLocalMonitor and is removed once.
        unsafe { NSEvent::removeMonitor(&self.monitor) };
    }
}

pub fn connect_canvas(
    canvas: &Canvas,
    window: &native::Window,
    events: &Sender<HostEvent>,
) -> Result<CanvasEvents> {
    let view = canvas_view(canvas);
    let mtm = view.mtm();
    let observer = EventObserver::new(mtm, events);
    // AppKit does not retain the tracking owner. The guard stores it until after
    // removing the tracking area, and the area follows the canvas during resize.
    let tracking = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            mtm.alloc(),
            view.bounds(),
            NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveInKeyWindow
                | NSTrackingAreaOptions::InVisibleRect,
            Some(&observer),
            None,
        )
    };
    view.addTrackingArea(&tracking);
    window
        .as_window()
        .as_app_kit()
        .setAcceptsMouseMovedEvents(true);
    Ok(CanvasEvents {
        view,
        tracking,
        _observer: observer,
    })
}

pub async fn canvas_event(canvas: &Canvas, position: LogicalPosition) -> HostEvent {
    let view = canvas_view(canvas);
    macro_rules! poll_canvas {
        ($canvas:expr) => {{
            let canvas = $canvas;
            select! {
                point = canvas.wait_mouse_move().fuse() => HostEvent::Input(WindowEvent::PointerMoved {
                    position: LogicalPosition::new(point.x as f32, point.y as f32),
                }),
                native_button = canvas.wait_mouse_down().fuse() => {
                    if let Some(window) = view.window() {
                        window.makeFirstResponder(Some(&view));
                    }
                    HostEvent::Input(WindowEvent::PointerPressed {
                        position: pointer_position(&view, position),
                        button: button(native_button),
                    })
                },
                native_button = canvas.wait_mouse_up().fuse() => HostEvent::Input(WindowEvent::PointerReleased {
                    position: pointer_position(&view, position),
                    button: button(native_button),
                }),
                delta = canvas.wait_mouse_wheel().fuse() => HostEvent::Input(WindowEvent::PointerScrolled {
                    position: pointer_position(&view, position),
                    delta_x: delta.x as f32,
                    delta_y: delta.y as f32,
                }),
                text = mapped_key(|| canvas.wait_key_down()).fuse() => {
                    HostEvent::Input(WindowEvent::KeyPressed { text })
                },
                text = mapped_key(|| canvas.wait_key_up()).fuse() => {
                    HostEvent::Input(WindowEvent::KeyReleased { text })
                },
                character = printable(|| canvas.wait_key_char()).fuse() => HostEvent::Text(character),
            }
        }};
    }
    match canvas {
        Canvas::Gpu(canvas) => poll_canvas!(canvas),
        Canvas::Software(canvas) => poll_canvas!(canvas),
    }
}

fn pointer_position(view: &NSView, fallback: LogicalPosition) -> LogicalPosition {
    let Some(window) = view.window() else {
        return fallback;
    };
    let point = view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
    let bounds = view.bounds();
    let x = point.x - bounds.origin.x;
    let y = point.y - bounds.origin.y;
    let y = if view.isFlipped() {
        y
    } else {
        bounds.size.height - y
    };
    LogicalPosition::new(x as f32, y as f32)
}

fn button(value: MouseButton) -> PointerEventButton {
    match value {
        MouseButton::Left => PointerEventButton::Left,
        MouseButton::Right => PointerEventButton::Right,
        MouseButton::Middle => PointerEventButton::Middle,
        _ => PointerEventButton::Other,
    }
}

async fn mapped_key<F: Future<Output = KeyCode>>(mut read: impl FnMut() -> F) -> SharedString {
    loop {
        // Ordinary printable keys also fire Winio's character callback. Leave
        // the future pending so a key code cannot consume the character event.
        if let Some(text) = key_text(read().await) {
            return text;
        }
    }
}

async fn printable<F: Future<Output = char>>(mut read: impl FnMut() -> F) -> char {
    loop {
        let character = read().await;
        if !character.is_control() && !('\u{f700}'..='\u{f747}').contains(&character) {
            return character;
        }
    }
}

fn key_text(value: KeyCode) -> Option<SharedString> {
    let flags = NSEvent::modifierFlags_class();
    let key = match value {
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Enter => Key::Return,
        KeyCode::Esc => Key::Escape,
        KeyCode::Tab if flags.contains(NSEventModifierFlags::Shift) => Key::Backtab,
        KeyCode::Tab => Key::Tab,
        KeyCode::Delete => Key::Delete,
        KeyCode::Insert => Key::Insert,
        KeyCode::Left => Key::LeftArrow,
        KeyCode::Right => Key::RightArrow,
        KeyCode::Up => Key::UpArrow,
        KeyCode::Down => Key::DownArrow,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Shift => Key::Shift,
        KeyCode::Control => Key::Control,
        KeyCode::Alt => Key::Alt,
        KeyCode::Super | KeyCode::Meta => Key::Meta,
        KeyCode::F(1) => Key::F1,
        KeyCode::F(2) => Key::F2,
        KeyCode::F(3) => Key::F3,
        KeyCode::F(4) => Key::F4,
        KeyCode::F(5) => Key::F5,
        KeyCode::F(6) => Key::F6,
        KeyCode::F(7) => Key::F7,
        KeyCode::F(8) => Key::F8,
        KeyCode::F(9) => Key::F9,
        KeyCode::F(10) => Key::F10,
        KeyCode::F(11) => Key::F11,
        KeyCode::F(12) => Key::F12,
        // Winio suppresses text callbacks for Command shortcuts.
        KeyCode::Char(character) if flags.contains(NSEventModifierFlags::Command) => {
            return Some(character.to_lowercase().to_string().into());
        }
        _ => return None,
    };
    Some(key.into())
}

struct AppKitTimer(native::Timer);

impl Drop for AppKitTimer {
    fn drop(&mut self) {
        let _ = self.0.stop();
    }
}

pub async fn wait_timer(delay: Option<Duration>) -> Result<()> {
    let Some(delay) = delay else {
        return std::future::pending().await;
    };
    let mut timer = AppKitTimer(native::Timer::new(delay.max(Duration::from_millis(1)))?);
    timer.0.start()?;
    timer.0.wait().await;
    Ok(())
}
