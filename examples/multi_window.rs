//! Smoke-test multiple native windows, their callbacks, and reopening Layout.
use slint_winio_adapter::{Graphics, Result, multi_window, native, rich_edit::RichEdit, slint};
use slint::{ComponentHandle, Timer};
use std::{cell::RefCell, rc::Rc, time::Duration};

slint::slint! {
    export component ProbeWindow inherits Window {
        in property <string> caption;
        in property <bool> controls-enabled: true;
        title: caption;
        preferred-width: 360px;
        preferred-height: 190px;
        Text {
            text: root.caption;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
    }
}

fn new_window(label: &str) -> ProbeWindow {
    let window = ProbeWindow::new().expect("create probe window");
    window.set_caption(label.into());
    window.show().expect("show probe window");
    window
}

fn main() -> slint_winio_adapter::Result<()> {
    let smoke = std::env::args().any(|argument| argument == "--smoke");
    let software = std::env::args().any(|argument| argument == "--software");
    let graphics = if software {
        Graphics::Software
    } else {
        Graphics::Wgpu
    };
    multi_window::run("org.slintrad.studio.hostprobe", graphics, |session| {
        probe(session, smoke)
    })
}

async fn probe(session: multi_window::Session, smoke: bool) -> slint_winio_adapter::Result<()> {
    let shell = new_window("Studio host probe");
    let second = Rc::new(RefCell::new(Some(new_window("Layout host probe"))));
    let third = new_window("Settings host probe");
    if smoke {
        let mut owner = None;
        let mut control = None;
        session.mount(
            &shell,
            "host-probe",
            ProbeWindow::get_controls_enabled,
            |form| {
                owner = Some(form.window.clone());
                let editor = RichEdit::new(&*form.window.borrow(), "Host probe notes");
                let node = editor
                    .as_ref()
                    .map(|editor| editor.node().clone())
                    .unwrap_or_else(|_| form.label("Unable to build host probe editor"));
                control = Some(editor);
                node
            },
        )?;
        let editor = control.ok_or("Host probe was not mounted")??;
        let owner = owner.ok_or("Host probe has no native window")?;
        let caption = shell.as_weak();
        editor.on_edit(move || {
            if let Some(shell) = caption.upgrade() {
                shell.set_caption("Native edit received".into());
            }
            Ok(())
        });
        shell.set_controls_enabled(false);
        let enabled_shell = shell.as_weak();
        let enabled_editor = editor.clone();
        let secondary = second.clone();
        let shell = shell.as_weak();
        let third = third.as_weak();
        let host = session.clone();
        let verify_and_reopen = move || {
            let original = secondary.borrow_mut().take().unwrap();
            assert_eq!(shell.unwrap().get_caption(), "Native edit received");
            assert_eq!(editor.text().expect("read native edit"), "X");
            assert!(host.has_presented(original.window()));
            original.hide().expect("close Layout");
            drop(original);
            *secondary.borrow_mut() = Some(new_window("Layout host probe reopened"));
            Timer::single_shot(Duration::from_millis(800), move || {
                assert!(host.has_presented(secondary.borrow().as_ref().unwrap().window()));
                assert!(host.has_presented(third.unwrap().window()));
                assert!(host.has_presented(shell.unwrap().window()));
                slint::quit_event_loop().expect("quit the probe event loop");
            });
        };
        Timer::single_shot(Duration::from_millis(300), move || {
            check_native_editor(&owner.borrow(), false).expect("the host disabled its editor");
            enabled_editor
                .node()
                .set_sensitive(false)
                .expect("disable the editor");
            enabled_shell.unwrap().set_controls_enabled(true);
            Timer::single_shot(Duration::from_millis(230), move || {
                check_native_editor(&owner.borrow(), false).expect("the editor stayed disabled");
                enabled_editor
                    .node()
                    .set_sensitive(true)
                    .expect("re-enable the editor");
                check_native_editor(&owner.borrow(), true).expect("type in the native host probe");
                Timer::single_shot(Duration::from_millis(350), verify_and_reopen);
            });
        });
    }
    session.wait().await?;
    if smoke {
        println!(
            "Verified native Rich Edit enabled state and callback, opened two secondary windows, and reopened Layout"
        );
    }
    drop((shell, second, third));
    Ok(())
}

#[cfg(windows)]
fn check_native_editor(owner: &native::Window, enabled: bool) -> Result<()> {
    use slint_winio_adapter::winio::handle::AsContainer;
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::{FindWindowExW, SendMessageW, WM_CHAR},
    };
    // SAFETY: The owner and the sole Rich Edit child belong to this fixture.
    unsafe {
        let editor = FindWindowExW(
            owner.as_container().as_win32(),
            std::ptr::null_mut(),
            windows_sys::w!("RICHEDIT50W"),
            std::ptr::null(),
        );
        if editor.is_null() {
            return Err("The host probe has no native Win32 editor".into());
        }
        if (IsWindowEnabled(editor) != 0) != enabled {
            return Err("The Win32 editor did not apply the expected enabled state".into());
        }
        if enabled {
            SendMessageW(editor, WM_CHAR, 'X' as usize, 0);
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn check_native_editor(owner: &native::Window, enabled: bool) -> Result<()> {
    use gtk4::prelude::*;
    use slint_winio_adapter::winio::handle::AsContainer;
    let handle = owner.as_container();
    let parent = handle.to_gtk();
    let mut child = parent.first_child();
    while let Some(view) = child {
        child = view.next_sibling();
        if let Some(text) = view
            .downcast::<gtk4::ScrolledWindow>()
            .ok()
            .and_then(|scroll| scroll.child().and_downcast::<gtk4::TextView>())
        {
            if text.is_sensitive() != enabled {
                return Err("The GTK editor did not apply the expected enabled state".into());
            }
            if enabled {
                text.buffer().insert_at_cursor("X");
            }
            return Ok(());
        }
    }
    Err("The host probe has no native GTK editor".into())
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // Simulate input through AppKit's focused text input method.
fn check_native_editor(owner: &native::Window, enabled: bool) -> Result<()> {
    use objc2_app_kit::{NSScrollView, NSTextView};
    use objc2_foundation::NSString;
    use slint_winio_adapter::winio::handle::AsContainer;
    let handle = owner.as_container();
    let editor = handle
        .as_app_kit()
        .subviews()
        .iter()
        .find_map(|view| {
            view.downcast::<NSScrollView>()
                .ok()?
                .documentView()?
                .downcast::<NSTextView>()
                .ok()
        })
        .ok_or("The host probe has no native AppKit editor")?;
    if editor.isEditable() != enabled {
        return Err("The AppKit editor did not apply the expected enabled state".into());
    }
    if !enabled {
        return Ok(());
    }
    let window = editor
        .window()
        .ok_or("The host probe editor has no AppKit window")?;
    if !window.makeFirstResponder(Some(&editor)) {
        return Err("The host probe editor could not take focus".into());
    }
    // SAFETY: The attached, focused NSTextView receives a valid NSString.
    unsafe { editor.insertText(NSString::from_str("X").as_ref()) };
    Ok(())
}
