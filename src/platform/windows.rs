use super::super::{HostEvent, Result, layout::Node, native};
use async_channel::Sender;
use futures_util::{FutureExt, select};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::{HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};
use winio::{
    handle::{AsContainer, AsWidget, AsWindow},
    primitive::{KeyCode, MouseButton, Size},
};

#[path = "windows_toolbar.rs"]
mod command_strip;
#[path = "windows_controls.rs"]
mod controls;
#[path = "windows_surface.rs"]
pub mod surface;
pub use command_strip::{command_toolbar, native_child};
pub use controls::{
    ensure_control_font, forget_control_font, measure_control_text, set_control_font, size_combo,
};

pub fn configure_main(_window: &native::Window, _minimum: Option<Size>) -> Result<()> {
    Ok(())
}
/// Win32 sizes and styles the individual controls when they are created.
pub fn style_form_window(_window: &native::Window) {}
pub fn connect_size_events(_window: &native::Window, _events: &Sender<HostEvent>) -> Result<()> {
    // The Win32 backend already reports the allocated client size via WM_SIZE.
    Ok(())
}
pub async fn drive<F: std::future::Future>(future: F) -> F::Output {
    use std::{
        pin::pin,
        sync::Arc,
        task::{Context, Wake, Waker},
    };
    struct UiWake {
        thread: u32,
        inner: Waker,
    }
    impl Wake for UiWake {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            // Winio beta's APC wake can leave MsgWaitForMultipleObjectsEx asleep.
            // A queued message also wakes GPU, worker and timer futures promptly.
            unsafe {
                PostThreadMessageW(self.thread, WM_NULL, 0, 0);
            }
            self.inner.wake_by_ref();
        }
    }
    // Establish this UI thread's queue before any background future can wake it.
    let thread = unsafe {
        let mut msg = std::mem::zeroed();
        PeekMessageW(
            &mut msg,
            std::ptr::null_mut(),
            WM_NULL,
            WM_NULL,
            PM_NOREMOVE,
        );
        windows_sys::Win32::System::Threading::GetCurrentThreadId()
    };
    let mut future = pin!(future);
    std::future::poll_fn(|cx| {
        let wake = Waker::from(Arc::new(UiWake {
            thread,
            inner: cx.waker().clone(),
        }));
        future.as_mut().poll(&mut Context::from_waker(&wake))
    })
    .await
}
pub fn set_dialog_minimum(_window: &native::Window, _size: Size) -> Result<()> {
    Ok(())
}
pub fn configure_button_icon(_button: &native::Button) -> Result<()> {
    Ok(())
}
pub fn lower_group_frame(frame: &native::GroupBox) -> Result<()> {
    use winio::handle::AsWidget;
    // Shared layout places the frame and its controls in the same container.
    // Winio's GroupBox also owns an empty child View; above its siblings that
    // View intercepts pointer input even though the controls are still painted.
    // Keep this decorative frame behind the actual interactive sibling widgets.
    let hwnd = frame.as_widget().as_win32();
    // The frame is decorative: its content uses the shared sibling layout,
    // not Winio's inner View. Hide that unused View, and clip background paint
    // against higher siblings. Z-order alone fixes hit testing but does not
    // stop a GDI erase from painting white over the visible controls.
    unsafe {
        ShowWindow(frame.as_container().as_win32(), SW_HIDE);
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style | WS_CLIPSIBLINGS as isize);
    }
    if unsafe {
        SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

struct NotificationContext {
    controls: std::collections::HashMap<usize, (&'static str, u32, u8)>,
    send: Sender<&'static str>,
}
pub struct ControlEvents {
    window: windows_sys::Win32::Foundation::HWND,
    context: Box<NotificationContext>,
    receive: async_channel::Receiver<&'static str>,
}
impl ControlEvents {
    pub fn new(window: &native::Window, nodes: &[(&'static str, Node)]) -> Result<Self> {
        use super::super::controls::Control;
        let (send, receive) = async_channel::unbounded();
        let mut controls = std::collections::HashMap::new();
        for (id, node) in nodes {
            let control = node.control()?;
            let control = control.borrow();
            let code = match &*control {
                Control::Button(_) | Control::Check(_) | Control::Radio(_) => BN_CLICKED,
                Control::Choice(_) => CBN_SELCHANGE,
                Control::Entry(_) => EN_CHANGE,
                _ => continue,
            };
            let check = match &*control {
                Control::Check(_) => 1,
                Control::Radio(_) => 2,
                _ => 0,
            };
            controls.insert(control.hwnd() as usize, (*id, code, check));
        }
        let context = Box::new(NotificationContext { controls, send });
        // Winio puts child controls in a View inside the top-level window.
        // WM_COMMAND is sent to that immediate container, not the outer window.
        let window = window.as_container().as_win32();
        let address = (&*context as *const NotificationContext) as usize;
        // The boxed context stays at this address until this guard removes the
        // subclass. All control handles and the parent belong to the UI thread.
        if unsafe {
            windows_sys::Win32::UI::Shell::SetWindowSubclass(
                window,
                Some(control_notifications),
                address,
                address,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(Self {
            window,
            context,
            receive,
        })
    }
    pub async fn next(&self) -> &'static str {
        match self.receive.recv().await {
            Ok(id) => id,
            Err(_) => std::future::pending().await,
        }
    }
}
impl Drop for ControlEvents {
    fn drop(&mut self) {
        let address = (&*self.context as *const NotificationContext) as usize;
        // The context remains alive during removal, including any final native
        // callback. Destroyed windows have already discarded their subclasses.
        unsafe {
            if IsWindow(self.window) != 0 {
                windows_sys::Win32::UI::Shell::RemoveWindowSubclass(
                    self.window,
                    Some(control_notifications),
                    address,
                );
            }
        }
    }
}
unsafe extern "system" fn control_notifications(
    window: windows_sys::Win32::Foundation::HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
    _id: usize,
    data: usize,
) -> isize {
    // WM_COMMAND reports the originating child handle. Queue every relevant
    // notification: cancelling Winio beta's per-message futures can lose edits
    // when a worker/redraw completes at the same time or several edits arrive.
    if message == WM_COMMAND && lparam != 0 && data != 0 {
        let context = unsafe { &*(data as *const NotificationContext) };
        if let Some((id, code, check)) = context.controls.get(&(lparam as usize))
            && ((wparam >> 16) & 0xffff) as u32 == *code
        {
            // Winio uses BS_CHECKBOX/BS_RADIOBUTTON, whose state is application-
            // managed. Preserve that behavior when queuing their click directly.
            if *check != 0 {
                let child = lparam as windows_sys::Win32::Foundation::HWND;
                let on = *check == 2 || unsafe { SendMessageW(child, BM_GETCHECK, 0, 0) } == 0;
                unsafe {
                    SendMessageW(child, BM_SETCHECK, usize::from(on), 0);
                }
            }
            let _ = context.send.try_send(*id);
        }
    }
    unsafe { windows_sys::Win32::UI::Shell::DefSubclassProc(window, message, wparam, lparam) }
}
pub fn configure_dialog(window: &native::Window, parent: &native::Window) -> Result<()> {
    // Both owned native windows live on this UI thread and outlive this relationship.
    unsafe {
        SetWindowLongPtrW(
            window.as_window().as_win32(),
            GWLP_HWNDPARENT,
            parent.as_window().as_win32() as isize,
        );
    }
    Ok(())
}
pub fn configure_dialog_keys(window: &native::Window, primary: &Node, cancel: &Node) -> Result<()> {
    let primary = primary.control()?.borrow().hwnd();
    let cancel = cancel.control()?.borrow().hwnd();
    // Winio's loop calls IsDialogMessage. Standard dialog IDs supply Enter/Escape
    // and tab navigation without a second event loop or global keyboard hook.
    unsafe {
        SetWindowLongPtrW(primary, GWLP_ID, 1);
        SetWindowLongPtrW(cancel, GWLP_ID, 2);
        SendMessageW(window.as_window().as_win32(), WM_USER + 1, 1, 0);
    }
    Ok(())
}
pub(crate) fn focus_window(window: &native::Window) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};
    // The host owns this HWND on the current event-loop thread.
    unsafe {
        let hwnd = window.as_window().as_win32();
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
}
pub fn set_modal(parent: &mut native::Window, on: bool) -> Result<()> {
    // The parent belongs to this UI thread; it remains alive until the dialog closes.
    unsafe {
        let hwnd = parent.as_window().as_win32();
        EnableWindow(hwnd, i32::from(!on));
        if !on {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow(hwnd);
        }
    }
    Ok(())
}
pub fn style_control(node: &Node, _id: &str, _scope: &str) -> Result<()> {
    let control = node.control()?;
    let control = control.borrow();
    if let super::super::controls::Control::Choice(_) = &*control {
        controls::outline_combo(control.hwnd())?;
    }
    Ok(())
}
pub fn scale(window: &native::Window) -> f32 {
    // Borrowing a live window guarantees the handle is valid during this call.
    unsafe { GetDpiForWindow(window.as_window().as_win32()).max(96) as f32 / 96. }
}
pub fn set_client_size(window: &mut native::Window, size: Size) -> Result<()> {
    let scale = f64::from(scale(window));
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: (size.width * scale).round() as i32,
        bottom: (size.height * scale).round() as i32,
    };
    let style = window.style()?;
    let ex_style = window.ex_style()?;
    // RECT is initialized, the style values belong to this live window.
    if unsafe {
        windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi(
            &mut rect,
            style,
            0,
            ex_style,
            (scale * 96.) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    window.set_size(Size::new(
        f64::from(rect.right - rect.left) / scale,
        f64::from(rect.bottom - rect.top) / scale,
    ))?;
    Ok(())
}

pub fn center_progress_dialog(window: &native::Window, owner: &native::Window) -> Result<()> {
    let owner = owner.as_window().as_win32();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // The owner handle is live. Work-area coordinates exclude the taskbar.
    let monitor = unsafe { MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST) };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // Moving onto a monitor with a different DPI can resize the popup immediately.
    for _ in 0..2 {
        let bounds = window_bounds(window)?;
        let origin = centered_origin(info.rcWork, bounds);
        if origin == (bounds.left, bounds.top) {
            break;
        }
        move_dialog(window, origin)?;
    }
    Ok(())
}

pub fn dialog_origin(window: &native::Window) -> Result<(i32, i32)> {
    let bounds = window_bounds(window)?;
    Ok((bounds.left, bounds.top))
}

fn window_bounds(window: &native::Window) -> Result<RECT> {
    let mut bounds = RECT::default();
    // The borrowed window keeps its handle valid while the OS fills bounds.
    if unsafe { GetWindowRect(window.as_window().as_win32(), &mut bounds) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(bounds)
}

pub fn move_dialog(window: &native::Window, (x, y): (i32, i32)) -> Result<()> {
    // The live window's size, activation, and stacking order stay under Winio's control.
    if unsafe {
        SetWindowPos(
            window.as_window().as_win32(),
            std::ptr::null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

fn centered_origin(work: RECT, window: RECT) -> (i32, i32) {
    let x = work.left + ((work.right - work.left - (window.right - window.left)) / 2).max(0);
    let y = work.top + ((work.bottom - work.top - (window.bottom - window.top)) / 2).max(0);
    (x, y)
}

#[cfg(test)]
mod centering_tests {
    use super::*;

    #[test]
    fn centers_using_monitor_work_area_and_popup_outer_size() {
        let work = RECT {
            left: -1600,
            top: 40,
            right: 0,
            bottom: 900,
        };
        let popup = RECT {
            left: 100,
            top: 100,
            right: 420,
            bottom: 220,
        };
        assert_eq!(centered_origin(work, popup), (-960, 410));

        // An oversized window still starts within the work area.
        let oversized = RECT {
            right: 1800,
            bottom: 1000,
            ..RECT::default()
        };
        assert_eq!(centered_origin(work, oversized), (-1600, 40));
    }
}

pub struct CanvasEvents(Option<(windows_sys::Win32::Foundation::HWND, Box<Sender<HostEvent>>)>);

impl Drop for CanvasEvents {
    fn drop(&mut self) {
        if let Some((window, sender)) = &self.0 {
            let id = (&**sender as *const Sender<HostEvent>) as usize;
            // The sender stays alive until the subclass is removed on the GUI thread.
            unsafe {
                windows_sys::Win32::UI::Shell::RemoveWindowSubclass(
                    *window,
                    Some(canvas_paint),
                    id,
                );
            }
        }
    }
}

pub fn connect_canvas(
    canvas: &super::super::rendering::Canvas,
    _window: &native::Window,
    events: &Sender<HostEvent>,
) -> Result<CanvasEvents> {
    let super::super::rendering::Canvas::Software(canvas) = canvas else {
        return Ok(CanvasEvents(None));
    };
    let window = canvas.as_widget().as_win32();
    let sender = Box::new(events.clone());
    let id = (&*sender as *const Sender<HostEvent>) as usize;
    // The canvas and subclass guard belong to the GUI thread.
    if unsafe {
        windows_sys::Win32::UI::Shell::SetWindowSubclass(window, Some(canvas_paint), id, id)
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(CanvasEvents(Some((window, sender))))
}

unsafe extern "system" fn canvas_paint(
    window: windows_sys::Win32::Foundation::HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
    _id: usize,
    sender: usize,
) -> isize {
    if message == WM_PAINT {
        // The guard owns this sender for the lifetime of the subclass.
        let sender = unsafe { &*(sender as *const Sender<HostEvent>) };
        let _ = sender.try_send(HostEvent::Resize);
    }
    // Win32 still owns validation of the canvas update region.
    unsafe { windows_sys::Win32::UI::Shell::DefSubclassProc(window, message, wparam, lparam) }
}
pub async fn canvas_event(
    canvas: &super::super::rendering::Canvas,
    position: slint::LogicalPosition,
) -> HostEvent {
    macro_rules! poll_canvas { ($canvas:expr) => {{ let canvas = $canvas;
    select! {
        p=canvas.wait_mouse_move().fuse()=>HostEvent::Input(WindowEvent::PointerMoved{position:slint::LogicalPosition::new(p.x as f32,p.y as f32)}),
        b=canvas.wait_mouse_down().fuse()=>HostEvent::Input(WindowEvent::PointerPressed{position,button:button(b)}),
        b=canvas.wait_mouse_up().fuse()=>HostEvent::Input(WindowEvent::PointerReleased{position,button:button(b)}),
        d=canvas.wait_mouse_wheel().fuse()=>HostEvent::Input(WindowEvent::PointerScrolled{position,delta_x:d.x as f32,delta_y:d.y as f32}),
        k=canvas.wait_key_down().fuse()=>key_text(k).map_or(HostEvent::Idle,|text|HostEvent::Input(WindowEvent::KeyPressed{text})),
        k=canvas.wait_key_up().fuse()=>key_text(k).map_or(HostEvent::Idle,|text|HostEvent::Input(WindowEvent::KeyReleased{text})),
        c=canvas.wait_key_char().fuse()=>if c.is_control(){HostEvent::Idle}else{HostEvent::Text(c)},
    }
    }}; }
    match canvas {
        super::super::rendering::Canvas::Gpu(c) => poll_canvas!(c),
        super::super::rendering::Canvas::Software(c) => poll_canvas!(c),
    }
}
fn button(b: MouseButton) -> PointerEventButton {
    match b {
        MouseButton::Left => PointerEventButton::Left,
        MouseButton::Right => PointerEventButton::Right,
        MouseButton::Middle => PointerEventButton::Middle,
        _ => PointerEventButton::Other,
    }
}
fn key_text(k: KeyCode) -> Option<slint::SharedString> {
    Some(match k {
        KeyCode::Backspace => Key::Backspace.into(),
        KeyCode::Enter => Key::Return.into(),
        KeyCode::Esc => Key::Escape.into(),
        KeyCode::Tab => Key::Tab.into(),
        KeyCode::Delete => Key::Delete.into(),
        KeyCode::Insert => Key::Insert.into(),
        KeyCode::Left => Key::LeftArrow.into(),
        KeyCode::Right => Key::RightArrow.into(),
        KeyCode::Up => Key::UpArrow.into(),
        KeyCode::Down => Key::DownArrow.into(),
        KeyCode::Home => Key::Home.into(),
        KeyCode::End => Key::End.into(),
        KeyCode::PageUp => Key::PageUp.into(),
        KeyCode::PageDown => Key::PageDown.into(),
        KeyCode::Shift => Key::Shift.into(),
        KeyCode::Control => Key::Control.into(),
        KeyCode::Alt => Key::Alt.into(),
        KeyCode::Super | KeyCode::Meta => Key::Meta.into(),
        _ => return None,
    })
}

pub async fn wait_timer(delay: Option<std::time::Duration>) -> Result<()> {
    if let Some(delay) = delay {
        // Winio beta's native timer polls the application while borrowing its timer
        // registry. Cancelling another timer during that poll panics. The shared
        // async-io timer reactor wakes the UI runtime without that reentrant borrow.
        async_io::Timer::after(delay.max(std::time::Duration::from_millis(1))).await;
        Ok(())
    } else {
        std::future::pending().await
    }
}
