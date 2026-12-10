use slint_winio_adapter::{Node, Result};

#[cfg(windows)]
pub fn open(quality: &Node) -> Result<()> {
    use slint_winio_adapter::calibration::{BODY_FONT_PX, win32::FIELD_MIN_HEIGHT};
    use windows_sys::Win32::{
        Foundation::RECT,
        Graphics::Gdi::{GetObjectW, LOGFONTW},
        UI::{
            Controls::{COMBOBOXINFO, GetComboBoxInfo},
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::*,
        },
    };
    let combo = quality.control()?.borrow().hwnd();
    unsafe {
        let dpi = f64::from(GetDpiForWindow(combo).max(96));
        let mut bounds = RECT::default();
        let mut font = LOGFONTW::default();
        let font_handle = SendMessageW(combo, WM_GETFONT, 0, 0) as _;
        if IsWindowVisible(combo) == 0
            || GetWindowRect(combo, &mut bounds) == 0
            || (f64::from(bounds.bottom - bounds.top) * 96. / dpi - FIELD_MIN_HEIGHT).abs() > 1.
            || GetObjectW(
                font_handle,
                size_of::<LOGFONTW>() as i32,
                (&mut font as *mut LOGFONTW).cast(),
            ) == 0
            || font.lfWeight != 400
            || (f64::from(font.lfHeight.abs()) * 96. / dpi - f64::from(BODY_FONT_PX)).abs() > 0.75
        {
            return Err(
                "Win32 dropdown is clipped or its font does not match the calibration".into(),
            );
        }
        SendMessageW(combo, CB_SHOWDROPDOWN, 1, 0);
        let mut info = COMBOBOXINFO {
            cbSize: size_of::<COMBOBOXINFO>() as u32,
            ..Default::default()
        };
        let mut list = RECT::default();
        let popup_ok = GetComboBoxInfo(combo, &mut info) != 0
            && IsWindowVisible(info.hwndList) != 0
            && GetClientRect(info.hwndList, &mut list) != 0
            && i64::from(list.bottom - list.top)
                >= 3 * SendMessageW(combo, CB_GETITEMHEIGHT, 0, 0) as i64;
        SendMessageW(combo, CB_SHOWDROPDOWN, 0, 0);
        if !popup_ok {
            return Err("Win32 dropdown popup cannot show all three fixture choices".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
pub fn select(quality: &Node, apply: &Node) -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let combo = quality.control()?.borrow().hwnd();
    let button = apply.control()?.borrow().hwnd();
    unsafe {
        SendMessageW(combo, CB_SETCURSEL, 1, 0);
        let notification = (GetDlgCtrlID(combo) as usize & 0xffff) | (CBN_SELCHANGE as usize) << 16;
        SendMessageW(GetParent(combo), WM_COMMAND, notification, combo as isize);
        SendMessageW(button, BM_CLICK, 0, 0);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn open(quality: &Node) -> Result<()> {
    use gtk4::prelude::*;
    let combo = quality
        .control()?
        .borrow()
        .gtk_widget()
        .downcast::<gtk4::DropDown>()
        .map_err(|_| "Missing GTK dropdown")?;
    let font = combo
        .pango_context()
        .font_description()
        .ok_or("Missing GTK font")?;
    let color = combo.color();
    if !combo.is_mapped()
        || combo.width() < 100
        || combo.height() < 30
        || font.weight() != gtk4::pango::Weight::Normal
        || [color.red(), color.green(), color.blue()]
            .iter()
            .any(|channel| *channel >= 0.08)
    {
        return Err("GTK dropdown is clipped or its font does not match the calibration".into());
    }
    combo.emit_activate();
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn select(quality: &Node, apply: &Node) -> Result<()> {
    use gtk4::prelude::*;
    let combo = quality
        .control()?
        .borrow()
        .gtk_widget()
        .downcast::<gtk4::DropDown>()
        .map_err(|_| "Missing GTK dropdown")?;
    let popup = combo
        .last_child()
        .and_downcast::<gtk4::Popover>()
        .ok_or("Missing GTK dropdown popup")?;
    if !popup.is_mapped() {
        return Err("GTK dropdown popup did not open".into());
    }
    popup.popdown();
    combo.set_selected(1);
    let button = apply
        .control()?
        .borrow()
        .gtk_widget()
        .downcast::<gtk4::Button>()
        .map_err(|_| "Missing GTK button")?;
    button.emit_clicked();
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn open(quality: &Node) -> Result<()> {
    use objc2_app_kit::NSComboBox;

    let combo = quality
        .control()?
        .borrow()
        .appkit_view()
        .downcast::<NSComboBox>()
        .map_err(|_| "Missing AppKit combo box")?;
    let size = combo.frame().size;
    if combo.isHidden() || combo.window().is_none() || size.width < 100. || size.height < 30. {
        return Err("AppKit combo box does not fit the calibrated layout".into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn select(quality: &Node, apply: &Node) -> Result<()> {
    use objc2_app_kit::{NSButton, NSComboBox, NSComboBoxSelectionDidChangeNotification};
    use objc2_foundation::NSNotificationCenter;
    let combo = quality
        .control()?
        .borrow()
        .appkit_view()
        .downcast::<NSComboBox>()
        .map_err(|_| "Missing AppKit combo box")?;
    let button = apply
        .control()?
        .borrow()
        .appkit_view()
        .downcast::<NSButton>()
        .map_err(|_| "Missing AppKit push button")?;
    // Programmatic selection does not guarantee a delegate callback. Posting
    // the matching native notification tests delivery through Winio's delegate.
    unsafe {
        combo.selectItemAtIndex(1);
        NSNotificationCenter::defaultCenter()
            .postNotificationName_object(NSComboBoxSelectionDidChangeNotification, Some(&combo));
        button.performClick(None);
    }
    Ok(())
}
