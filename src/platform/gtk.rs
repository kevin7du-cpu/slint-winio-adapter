use super::super::{HostEvent, Result, layout::Node, native};
use async_channel::Sender;
use gtk4::{gdk, glib, prelude::*};
use slint::platform::{PointerEventButton, WindowEvent};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};
use winio::{
    handle::{AsContainer, AsWidget, AsWindow},
    primitive::Size,
};
#[path = "gtk_folder_picker.rs"]
mod gtk_folder_picker;

pub(crate) fn select_folder(
    window: &native::Window,
    title: String,
    initial: std::path::PathBuf,
) -> impl std::future::Future<Output = Result<Option<std::path::PathBuf>>> + use<> {
    gtk_folder_picker::select_folder(window.as_window().to_gtk().clone(), title, initial)
}

pub(crate) fn choose_action(
    window: &native::Window,
    title: String,
    detail: String,
    buttons: [&'static str; 3],
) -> impl std::future::Future<Output = Result<Option<usize>>> + use<> {
    let parent = window.as_window().to_gtk().clone();
    async move {
        // A GTK grab suppresses compositor close requests for other windows in
        // the group. Block the settings content while keeping those requests.
        let content = parent.child().filter(|widget| widget.is_sensitive());
        if let Some(widget) = &content {
            widget.set_sensitive(false);
        }
        let dialog = gtk4::AlertDialog::builder()
            .message(title)
            .detail(detail)
            .modal(false)
            .buttons(buttons.to_vec())
            .cancel_button(2)
            .default_button(2)
            .build();
        let choice = dialog.choose_future(Some(&parent)).await;
        if let Some(widget) = content {
            widget.set_sensitive(true);
        }
        match choice {
            Ok(index) => Ok(usize::try_from(index).ok()),
            Err(error)
                if error.matches(gtk4::DialogError::Dismissed)
                    || error.matches(gtk4::DialogError::Cancelled)
                    || error.matches(gtk4::gio::IOErrorEnum::Cancelled) =>
            {
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    }
}

pub async fn drive<F: std::future::Future>(future: F) -> F::Output {
    future.await
}
fn client_scroll(window: &native::Window) -> Result<gtk4::ScrolledWindow> {
    let container = window.as_container().to_gtk();
    container
        .ancestor(gtk4::ScrolledWindow::static_type())
        .and_then(|w| w.downcast::<gtk4::ScrolledWindow>().ok())
        .ok_or_else(|| "Winio GTK client container has no scrolled window".into())
}
pub fn connect_size_events(window: &native::Window, events: &Sender<HostEvent>) -> Result<()> {
    let scroll = client_scroll(window)?;
    for adjustment in [scroll.hadjustment(), scroll.vadjustment()] {
        let events = events.clone();
        // Winio beta signals requested/default size changes, before GTK allocates
        // the viewport. Its adjustment page sizes change with the real allocation.
        // Queue a layout pass then, or a smaller form keeps its old footer position.
        adjustment.connect_page_size_notify(move |_| {
            let _ = events.try_send(HostEvent::Resize);
        });
    }
    Ok(())
}
pub fn set_dialog_minimum(window: &native::Window, size: Size) -> Result<()> {
    // Winio hosts GTK controls in a scrolled window. Its minimum must describe
    // the form's client area so GTK can add its own title bar and borders.
    let scroll = client_scroll(window)?;
    scroll.set_min_content_width(size.width.ceil() as i32);
    scroll.set_min_content_height(size.height.ceil() as i32);
    Ok(())
}
pub fn configure_button_icon(button: &native::Button) -> Result<()> {
    // Winio measures GTK's minimum size; a shrinkable Picture has zero minimum.
    let picture = button
        .as_widget()
        .to_gtk()
        .first_child()
        .and_then(|content| content.first_child())
        .and_then(|w| w.downcast::<gtk4::Picture>().ok())
        .ok_or("Winio GTK button has no icon picture")?;
    picture.set_can_shrink(false);
    Ok(())
}

pub fn configure_main(window: &native::Window, minimum: Option<Size>) -> Result<()> {
    let w = window.as_window().to_gtk().clone();
    w.add_css_class("paperdesk-native-toolbar");
    if let Some(size) = minimum {
        w.set_size_request(size.width.ceil() as i32, size.height.ceil() as i32);
    }

    thread_local! {
        static CONFIGURED_DISPLAYS: RefCell<Vec<gdk::Display>> = const { RefCell::new(Vec::new()) };
    }
    let display = WidgetExt::display(&w);
    CONFIGURED_DISPLAYS.with(|configured| {
        let mut configured = configured.borrow_mut();
        if !configured.contains(&display) {
            let css = gtk4::CssProvider::new();
            let font_size = super::super::calibration::BODY_FONT_PX;
            css.load_from_string(&format!("{}\n.paperdesk-native-toolbar {{background:#ffffff; color:#111111;}} .paperdesk-native-toolbar label,.paperdesk-native-toolbar button,.paperdesk-native-toolbar entry {{font-family:Ubuntu,sans-serif;font-size:{font_size}px;font-weight:400;color:#111111;}} .paperdesk-native-toolbar :disabled,.paperdesk-native-toolbar :disabled label{{color:#626262;}}",SCAN_DIALOG_CSS.replace("BODY_FONT_PX", &font_size.to_string())));
            gtk4::style_context_add_provider_for_display(
                &display, &css, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            configured.push(display);
        }
    });
    Ok(())
}
pub fn configure_dialog(window: &native::Window, parent: &native::Window) -> Result<()> {
    let w = window.as_window().to_gtk().clone();
    w.set_transient_for(Some(parent.as_window().to_gtk()));
    // GNOME attaches compositor-modal transients to the owner and moves both
    // together. Keep native ownership but guard the owner with sensitivity,
    // like the Win32 adapter, so Scan can be dragged independently.
    w.set_modal(false);
    w.set_destroy_with_parent(true);
    style_form_window(window);
    Ok(())
}
/// Apply the calibrated high-contrast form theme to a top-level native window.
pub fn style_form_window(window: &native::Window) {
    window
        .as_window()
        .to_gtk()
        .add_css_class("paperdesk-native-scan");
}
pub fn configure_dialog_keys(window: &native::Window, primary: &Node, cancel: &Node) -> Result<()> {
    let w = window.as_window().to_gtk().clone();
    let p = primary.control()?.borrow().gtk_widget();
    let c = cancel.control()?.borrow().gtk_widget();
    w.set_default_widget(Some(&p));
    let keys = gtk4::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            if let Ok(button) = c.clone().downcast::<gtk4::Button>() {
                button.emit_clicked();
            }
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    w.add_controller(keys);
    Ok(())
}
pub(crate) fn focus_window(window: &native::Window) {
    window.as_window().to_gtk().present();
}
pub fn set_modal(parent: &mut native::Window, on: bool) -> Result<()> {
    let parent = parent.as_window().to_gtk();
    if let Some(content) = parent.child() {
        content.set_sensitive(!on);
    }
    if !on {
        parent.present();
    }
    Ok(())
}
pub fn style_control(node: &Node, id: &str, _scope: &str) -> Result<()> {
    let widget = node.control()?.borrow().gtk_widget();
    widget.set_widget_name(id);
    if id == "scan-error" {
        widget.add_css_class("scan-error");
    }
    Ok(())
}
pub fn scale(window: &native::Window) -> f32 {
    window.as_window().to_gtk().scale_factor().max(1) as f32
}
pub fn set_client_size(window: &mut native::Window, size: Size) -> Result<()> {
    let outer = window.size()?;
    let client = window.client_size()?;
    window.set_size(Size::new(
        size.width + (outer.width - client.width).max(0.),
        size.height + (outer.height - client.height).max(0.),
    ))?;
    Ok(())
}
pub fn connect_canvas(
    canvas: &super::super::rendering::Canvas,
    window: &native::Window,
    events: &Sender<HostEvent>,
) -> Result<()> {
    connect_input(canvas.gtk_widget(), window.as_window().to_gtk(), events)
}
pub async fn canvas_event(
    _canvas: &super::super::rendering::Canvas,
    _position: slint::LogicalPosition,
) -> HostEvent {
    std::future::pending().await
}
pub async fn wait_timer(delay: Option<Duration>) -> Result<()> {
    match delay {
        Some(d) => glib::timeout_future(d.max(Duration::from_millis(1))).await,
        None => std::future::pending().await,
    }
    Ok(())
}
const SCAN_DIALOG_CSS: &str = r#"
.paperdesk-native-scan, .paperdesk-native-scan * {
    font-family: "Ubuntu", sans-serif;
    font-size: BODY_FONT_PXpx;
    font-weight: 400;
    /* Ubuntu's joined fi glyph obscures the f in fi-7030 and Configure. */
    font-feature-settings: "liga" 0, "clig" 0;
}
.paperdesk-native-scan { background-color: #f4f4f4; color: #111111; }
.paperdesk-native-scan label, .paperdesk-native-scan entry,
.paperdesk-native-scan button { color: #111111; }
.paperdesk-native-scan :disabled, .paperdesk-native-scan :disabled label { color: #626262; }
.paperdesk-native-scan .scan-title { font-size: 16px; font-weight: 400; }
.paperdesk-native-scan .section-title { font-weight: 400; }
.paperdesk-native-scan button { min-height: 22px; padding: 3px 10px; }
.paperdesk-native-scan entry { min-height: 22px; padding: 3px 8px; }
.paperdesk-native-scan checkbutton { min-height: 22px; padding: 0; }
.paperdesk-native-scan .scan-error { color: #b3261e; font-weight: 400; }
/* Keep chooser fields and their lists readable with either GTK theme. */
.paperdesk-native-scan dropdown > button {
    background-color: #ffffff;
    background-image: none;
    color: #111111;
    border-color: #aeb5bf;
    box-shadow: none;
}
.paperdesk-native-scan dropdown > button:hover,
.paperdesk-native-scan dropdown > button:checked {
    background-color: #ffffff;
    border-color: #5b7fa6;
}
.paperdesk-native-scan dropdown > button:disabled {
    background-color: #ffffff;
    color: #626262;
    border-color: #cbd0d8;
}
.paperdesk-native-scan dropdown popover > contents,
.paperdesk-native-scan dropdown popover listview,
.paperdesk-native-scan dropdown popover row,
.paperdesk-native-scan dropdown popover entry {
    background-color: #ffffff;
    background-image: none;
    color: #111111;
}
.paperdesk-native-scan dropdown popover row:hover { background-color: #edf3fb; }
.paperdesk-native-scan dropdown popover row:selected { background-color: #dbeafe; }
.paperdesk-native-scan dropdown popover row label,
.paperdesk-native-scan dropdown popover row image { color: #111111; }
"#;

fn connect_input(
    widget: &gtk4::Widget,
    native: &gtk4::Window,
    events: &Sender<HostEvent>,
) -> Result<()> {
    let area = widget
        .clone()
        .downcast::<gtk4::DrawingArea>()
        .ok()
        .or_else(|| {
            widget
                .first_child()
                .and_then(|w| w.downcast::<gtk4::DrawingArea>().ok())
        })
        .ok_or("Winio canvas did not provide its drawing area")?;
    let sender = events.clone();
    area.connect_map(move |_| {
        let _ = sender.try_send(HostEvent::Resize);
    });
    let sender = events.clone();
    area.connect_resize(move |_, _, _| {
        let _ = sender.try_send(HostEvent::Resize);
    });
    let sender = events.clone();
    widget.connect_scale_factor_notify(move |_| {
        let _ = sender.try_send(HostEvent::Resize);
    });
    let sender = events.clone();
    native.connect_is_active_notify(move |w| {
        let _ = sender.try_send(HostEvent::Input(WindowEvent::WindowActiveChanged(
            w.is_active(),
        )));
    });
    widget.set_focusable(true);
    let pointer = Rc::new(Cell::new(slint::LogicalPosition::default()));
    let motion = gtk4::EventControllerMotion::new();
    motion.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let sender = events.clone();
    let position = pointer.clone();
    motion.connect_motion(move |_, x, y| {
        let p = slint::LogicalPosition::new(x as f32, y as f32);
        position.set(p);
        let _ = sender.try_send(HostEvent::Input(WindowEvent::PointerMoved { position: p }));
    });
    let sender = events.clone();
    motion.connect_leave(move |_| {
        let _ = sender.try_send(HostEvent::Input(WindowEvent::PointerExited));
    });
    widget.add_controller(motion);
    let click = gtk4::GestureClick::new();
    click.set_button(0);
    click.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let sender = events.clone();
    click.connect_pressed(move |gesture, _, x, y| {
        if let Some(widget) = gesture.widget() {
            widget.grab_focus();
        }
        let _ = sender.try_send(HostEvent::Input(WindowEvent::PointerPressed {
            position: slint::LogicalPosition::new(x as f32, y as f32),
            button: pointer_button(gesture.current_button()),
        }));
    });
    let sender = events.clone();
    click.connect_released(move |gesture, _, x, y| {
        let _ = sender.try_send(HostEvent::Input(WindowEvent::PointerReleased {
            position: slint::LogicalPosition::new(x as f32, y as f32),
            button: pointer_button(gesture.current_button()),
        }));
    });
    widget.add_controller(click);
    let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::BOTH_AXES);
    scroll.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let sender = events.clone();
    scroll.connect_scroll(move |controller, x, y| {
        let units = if controller.unit() == gdk::ScrollUnit::Wheel {
            120.
        } else {
            1.
        };
        let _ = sender.try_send(HostEvent::Input(WindowEvent::PointerScrolled {
            position: pointer.get(),
            delta_x: -x as f32 * units,
            delta_y: -y as f32 * units,
        }));
        glib::Propagation::Stop
    });
    widget.add_controller(scroll);
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let sender = events.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if let Some(text) = key_text(key) {
            let _ = sender.try_send(HostEvent::Input(WindowEvent::KeyPressed { text }));
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    let sender = events.clone();
    keys.connect_key_released(move |_, key, _, _| {
        if let Some(text) = key_text(key) {
            let _ = sender.try_send(HostEvent::Input(WindowEvent::KeyReleased { text }));
        }
    });
    widget.add_controller(keys);
    Ok(())
}

fn pointer_button(button: u32) -> PointerEventButton {
    match button {
        1 => PointerEventButton::Left,
        2 => PointerEventButton::Middle,
        3 => PointerEventButton::Right,
        _ => PointerEventButton::Other,
    }
}
fn key_text(key: gdk::Key) -> Option<slint::SharedString> {
    use slint::platform::Key;
    Some(match key {
        gdk::Key::BackSpace => Key::Backspace.into(),
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab => Key::Tab.into(),
        gdk::Key::Return | gdk::Key::KP_Enter => Key::Return.into(),
        gdk::Key::Escape => Key::Escape.into(),
        gdk::Key::Delete => Key::Delete.into(),
        gdk::Key::Left => Key::LeftArrow.into(),
        gdk::Key::Right => Key::RightArrow.into(),
        gdk::Key::Up => Key::UpArrow.into(),
        gdk::Key::Down => Key::DownArrow.into(),
        gdk::Key::Home => Key::Home.into(),
        gdk::Key::End => Key::End.into(),
        gdk::Key::Page_Up => Key::PageUp.into(),
        gdk::Key::Page_Down => Key::PageDown.into(),
        gdk::Key::Shift_L | gdk::Key::Shift_R => Key::Shift.into(),
        gdk::Key::Control_L | gdk::Key::Control_R => Key::Control.into(),
        gdk::Key::Alt_L | gdk::Key::Alt_R => Key::Alt.into(),
        gdk::Key::Super_L | gdk::Key::Super_R => Key::Meta.into(),
        _ => key.to_unicode()?.to_string().into(),
    })
}
