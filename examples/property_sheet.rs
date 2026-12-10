//! Verify native modal tab pages, draft persistence, and OK/Cancel behavior.
use slint_winio_adapter::{
    Result, native, platform,
    property_sheet::{Page, Property, PropertySheet},
    winio::{self, primitive::Size},
};
use std::time::Duration;

const TITLE: &str = "Invoice properties calibration";
const FIRST: &str = "Keep draft";
const SECOND: &str = "Show totals";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attempt {
    ChangeAndAccept,
    Unchanged,
    Cancel,
    Close,
}

fn page(title: &str, id: u64, label: &str, checked: bool) -> Page {
    Page {
        title: title.into(),
        properties: vec![Property {
            id,
            label: label.into(),
            checked,
        }],
    }
}

fn main() -> Result<()> {
    let mut width: f64 = 600.;
    let mut smoke = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--smoke" => smoke = true,
            "--width" => width = args.next().ok_or("Missing owner width")?.parse()?,
            _ => return Err(format!("Unknown property sheet option {arg}").into()),
        }
    }
    if !width.is_finite() || width < 310. {
        return Err("Property Sheet fixture width must be at least 310 logical pixels".into());
    }
    winio::ui::App::builder()
        .name("org.paperdesk.winio.property-sheet")
        .build()?
        .block_on(platform::drive(async {
            let mut owner = native::Window::new()?;
            owner.set_text("Property sheet fixture owner")?;
            owner.set_size(Size::new(width, 270.))?;
            owner.set_visible(true)?;
            let general = page("General", 11, FIRST, false);
            if PropertySheet::new("invalid", vec![general.clone(), general.clone()]).is_ok() {
                return Err("Property sheet accepted duplicate field IDs".into());
            }
            let sheet =
                PropertySheet::new(TITLE, vec![general, page("Display", 12, SECOND, true)])?;
            if smoke {
                for (attempt, expected) in [
                    (
                        Attempt::ChangeAndAccept,
                        Some(vec![(11, true), (12, false)]),
                    ),
                    (Attempt::Unchanged, Some(vec![(11, false), (12, true)])),
                    (Attempt::Cancel, None),
                    (Attempt::Close, None),
                ] {
                    let response = drive_attempt(&owner, &sheet, attempt).await?;
                    println!("{attempt:?} returned {response:?}");
                    if response != expected {
                        return Err(format!(
                            "Unexpected native property sheet response for {attempt:?}"
                        )
                        .into());
                    }
                }
            } else {
                let response = sheet.show(&owner).await?;
                println!("native property sheet returned {response:?}");
            }
            owner.set_visible(false)?;
            Ok(())
        }))
}

#[cfg(windows)]
async fn drive_attempt(
    owner: &native::Window,
    sheet: &PropertySheet,
    attempt: Attempt,
) -> Result<Option<Vec<(u64, bool)>>> {
    let input = std::thread::spawn(move || {
        for _ in 0..70 {
            std::thread::sleep(Duration::from_millis(80));
            if let Some(result) = windows_attempt(attempt) {
                return result;
            }
        }
        Err::<(), String>("Native Win32 property sheet did not appear".into())
    });
    let result = sheet.show(owner).await;
    input
        .join()
        .map_err(|_| "Windows fixture driver panicked")??;
    result
}

#[cfg(not(windows))]
async fn drive_attempt(
    owner: &native::Window,
    sheet: &PropertySheet,
    attempt: Attempt,
) -> Result<Option<Vec<(u64, bool)>>> {
    use futures_util::{FutureExt, pin_mut, select};
    let display = sheet.show(owner).fuse();
    let drive = async {
        for _ in 0..55 {
            platform::wait_timer(Some(Duration::from_millis(100))).await?;
            if let Some(result) = desktop_attempt(attempt) {
                result?;
                return std::future::pending::<Result<()>>().await;
            }
        }
        Err::<(), _>("The native property sheet was not visible".into())
    }
    .fuse();
    pin_mut!(display, drive);
    select! {
        result = display => result,
        failure = drive => { failure?; Err("Property sheet driver exited early".into()) }
    }
}

#[cfg(windows)]
fn windows_attempt(attempt: Attempt) -> Option<std::result::Result<(), String>> {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, RECT},
        UI::{
            Controls::{
                BST_CHECKED, IsDlgButtonChecked, PSBTN_CANCEL, PSBTN_OK, PSM_GETCURRENTPAGEHWND,
                PSM_GETTABCONTROL, PSM_PRESSBUTTON, PSM_SETCURSEL, TCM_GETITEMCOUNT,
            },
            WindowsAndMessaging::{
                BM_CLICK, EnumWindows, GetDlgItem, GetWindowRect, GetWindowTextW,
                GetWindowThreadProcessId, SendMessageW, WM_CLOSE,
            },
        },
    };

    unsafe extern "system" fn locate(window: HWND, data: LPARAM) -> i32 {
        let mut process = 0;
        let mut text = [0u16; 120];
        // SAFETY: This callback receives a top-level HWND and local output values.
        unsafe {
            GetWindowThreadProcessId(window, &mut process);
        }
        if process != std::process::id() {
            return 1;
        }
        let length = unsafe { GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32) };
        if length > 0
            && TITLE
                .encode_utf16()
                .eq(text[..length as usize].iter().copied())
        {
            // SAFETY: We pass the matching output HWND to EnumWindows below.
            unsafe {
                *(data as *mut HWND) = window;
            }
            return 0;
        }
        1
    }

    let mut native: HWND = std::ptr::null_mut();
    // SAFETY: The HWND output and all child queries remain scoped to the observed fixture process.
    unsafe {
        EnumWindows(Some(locate), (&mut native as *mut HWND) as LPARAM);
        if native.is_null() {
            return None;
        }
        let tab = SendMessageW(native, PSM_GETTABCONTROL, 0, 0) as HWND;
        if tab.is_null() {
            return None;
        }
        let count = SendMessageW(tab, TCM_GETITEMCOUNT, 0, 0);
        let mut box_rect = RECT::default();
        GetWindowRect(native, &mut box_rect);
        println!(
            "native Windows sheet {} × {}, tabs {count}",
            box_rect.right - box_rect.left,
            box_rect.bottom - box_rect.top
        );
        let mut failure = None;
        if matches!(attempt, Attempt::ChangeAndAccept | Attempt::Cancel) {
            let first = SendMessageW(native, PSM_GETCURRENTPAGEHWND, 0, 0) as HWND;
            let first_field = GetDlgItem(first, 100);
            if first_field.is_null() {
                return None;
            }
            SendMessageW(first_field, BM_CLICK, 0, 0);
            SendMessageW(native, PSM_SETCURSEL, 1, 0);
            let second = SendMessageW(native, PSM_GETCURRENTPAGEHWND, 0, 0) as HWND;
            let second_field = GetDlgItem(second, 100);
            if first == second || second_field.is_null() {
                failure = Some(
                    "Windows property sheet could not switch to its second native page".to_owned(),
                );
            } else {
                SendMessageW(second_field, BM_CLICK, 0, 0);
                SendMessageW(native, PSM_SETCURSEL, 0, 0);
                if IsDlgButtonChecked(first, 100) != BST_CHECKED {
                    failure =
                        Some("The first page lost its checked draft after switching tabs".into());
                }
            }
        }
        match attempt {
            Attempt::Close => {
                SendMessageW(native, WM_CLOSE, 0, 0);
            }
            Attempt::Cancel => {
                SendMessageW(native, PSM_PRESSBUTTON, PSBTN_CANCEL as usize, 0);
            }
            _ => {
                SendMessageW(native, PSM_PRESSBUTTON, PSBTN_OK as usize, 0);
            }
        }
        Some(failure.map_or_else(
            || {
                if count == 2 {
                    Ok(())
                } else {
                    Err("Expected two native tabs".into())
                }
            },
            Err,
        ))
    }
}

#[cfg(target_os = "linux")]
fn desktop_attempt(attempt: Attempt) -> Option<Result<()>> {
    use gtk4::prelude::*;
    fn walk(widget: gtk4::Widget, children: &mut Vec<gtk4::Widget>) {
        let mut next = widget.first_child();
        children.push(widget);
        while let Some(child) = next {
            next = child.next_sibling();
            walk(child, children);
        }
    }
    let windows = gtk4::Window::toplevels();
    let window = (0..windows.n_items()).find_map(|index| {
        let window = windows.item(index).and_downcast::<gtk4::Window>()?;
        (window.is_visible() && window.title().is_some_and(|title| title == TITLE))
            .then_some(window)
    })?;
    let mut children = Vec::new();
    walk(window.clone().upcast(), &mut children);
    let tabs = children
        .iter()
        .find_map(|view| view.downcast_ref::<gtk4::Notebook>())?;
    let field = |label| {
        children.iter().find_map(|view| {
            let check = view.downcast_ref::<gtk4::CheckButton>()?;
            check
                .label()
                .is_some_and(|text| text == label)
                .then_some(check)
        })
    };
    let first = field(FIRST)?;
    let second = field(SECOND)?;
    println!(
        "native GtkNotebook sheet {} × {}, tabs {}",
        window.width(),
        window.height(),
        tabs.n_pages()
    );
    if matches!(attempt, Attempt::ChangeAndAccept | Attempt::Cancel) {
        first.activate();
        tabs.set_current_page(Some(1));
        second.activate();
        tabs.set_current_page(Some(0));
        if !first.is_active() {
            window.close();
            return Some(Err("GTK4 discarded the draft on page switch".into()));
        }
    }
    if attempt == Attempt::Close {
        window.close();
    } else {
        let action = if attempt == Attempt::Cancel {
            "Cancel"
        } else {
            "OK"
        };
        let button = children.iter().find_map(|view| {
            let button = view.downcast_ref::<gtk4::Button>()?;
            button
                .label()
                .is_some_and(|text| text == action)
                .then_some(button)
        })?;
        button.emit_clicked();
    }
    Some(if tabs.n_pages() == 2 {
        Ok(())
    } else {
        Err("Expected two native GTK4 pages".into())
    })
}

#[cfg(target_os = "macos")]
fn desktop_attempt(attempt: Attempt) -> Option<Result<()>> {
    use objc2::{MainThreadMarker, rc::Retained};
    use objc2_app_kit::{
        NSApplication, NSButton, NSControlStateValueOn, NSModalResponseCancel, NSTabView, NSView,
    };
    fn walk(view: Retained<NSView>, children: &mut Vec<Retained<NSView>>) {
        for child in view.subviews().iter() {
            walk(child, children);
        }
        children.push(view);
    }
    let main = MainThreadMarker::new()?;
    let app = NSApplication::sharedApplication(main);
    let window = app
        .windows()
        .iter()
        .find(|window| window.isVisible() && window.title().to_string() == TITLE)?;
    let mut children = Vec::new();
    walk(window.contentView()?, &mut children);
    let tabs = children
        .iter()
        .find_map(|view| view.downcast_ref::<NSTabView>())?;
    let first = tabs.tabViewItemAtIndex(0).view(main)?;
    let second = tabs.tabViewItemAtIndex(1).view(main)?;
    let checkbox = |parent, label: &str| -> Option<Retained<NSButton>> {
        let mut all = Vec::new();
        walk(parent, &mut all);
        all.into_iter().find_map(|view| {
            let check = view.downcast::<NSButton>().ok()?;
            (check.title().to_string() == label).then_some(check)
        })
    };
    let first = checkbox(first, FIRST)?;
    let second = checkbox(second, SECOND)?;
    let size = window.frame().size;
    println!(
        "native AppKit sheet {:.0} × {:.0}, tabs {}",
        size.width,
        size.height,
        tabs.numberOfTabViewItems()
    );
    if matches!(attempt, Attempt::ChangeAndAccept | Attempt::Cancel) {
        // SAFETY: These are native checkbox actions on owned fixture views.
        unsafe { first.performClick(None) };
        tabs.selectTabViewItemAtIndex(1);
        unsafe { second.performClick(None) };
        tabs.selectTabViewItemAtIndex(0);
        if first.state() != NSControlStateValueOn {
            window
                .sheetParent()?
                .endSheet_returnCode(&window, NSModalResponseCancel);
            return Some(Err("AppKit discarded the draft on page switch".into()));
        }
    }
    if attempt == Attempt::Close {
        window
            .sheetParent()?
            .endSheet_returnCode(&window, NSModalResponseCancel);
    } else {
        let action = if attempt == Attempt::Cancel {
            "Cancel"
        } else {
            "OK"
        };
        let button = children.iter().find_map(|view| {
            let button = view.downcast_ref::<NSButton>()?;
            (button.title().to_string() == action).then_some(button)
        })?;
        unsafe { button.performClick(None) };
    }
    Some(if tabs.numberOfTabViewItems() == 2 {
        Ok(())
    } else {
        Err("Expected two native AppKit tabs".into())
    })
}
