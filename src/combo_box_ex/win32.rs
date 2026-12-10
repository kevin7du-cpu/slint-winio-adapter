use super::{Choice, ImageList};
use crate::Result;
use async_channel::{Receiver, Sender};
use std::{io, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Controls::{
            CB_SETMINVISIBLE, CBEIF_IMAGE, CBEIF_SELECTEDIMAGE, CBEIF_TEXT, CBEM_GETCOMBOCONTROL,
            CBEM_INSERTITEMW, CBEM_SETIMAGELIST, COMBOBOXEXITEMW, I_IMAGENONE, ICC_USEREX_CLASSES,
            INITCOMMONCONTROLSEX, InitCommonControlsEx, WC_COMBOBOXEXW,
        },
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::EnableWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            CB_GETCURSEL, CB_GETITEMHEIGHT, CB_SETCURSEL, CBN_SELCHANGE, CBS_DROPDOWNLIST,
            CreateWindowExW, DestroyWindow, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER,
            SendMessageW, SetWindowPos, ShowWindow, WM_COMMAND, WS_CHILD, WS_TABSTOP, WS_VISIBLE,
        },
    },
};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

struct Signal {
    inner: HWND,
    send: Sender<()>,
}

pub(super) struct Control {
    parent: HWND,
    window: HWND,
    images: ImageList,
    signal: Box<Signal>,
    preferred_width: f64,
    changes: Receiver<()>,
}

impl Control {
    pub(super) fn new(
        parent: impl AsContainer,
        name: &str,
        choices: &[Choice],
        images: ImageList,
    ) -> Result<Self> {
        let request = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_USEREX_CLASSES,
        };
        // SAFETY: The control-class request remains valid for this call.
        if unsafe { InitCommonControlsEx(&request) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let parent = parent.as_container().as_win32();
        let name = wide(name);
        // SAFETY: The native parent and terminated name are valid during creation.
        let window = unsafe {
            CreateWindowExW(
                0,
                WC_COMBOBOXEXW,
                name.as_ptr(),
                WS_CHILD | WS_TABSTOP | WS_VISIBLE | CBS_DROPDOWNLIST as u32,
                0,
                0,
                260,
                220,
                parent,
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        if window.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: The ComboBoxEx owns the inner combo for the parent control's lifetime.
        let inner = unsafe { SendMessageW(window, CBEM_GETCOMBOCONTROL, 0, 0) } as HWND;
        let (send, changes) = async_channel::bounded(1);
        let mut widget = Self {
            parent,
            window,
            images,
            signal: Box::new(Signal { inner, send }),
            preferred_width: 0.,
            changes,
        };
        if inner.is_null() {
            return Err("Win32 ComboBoxEx did not expose its inner combo".into());
        }
        let font = f64::from(crate::calibration::BODY_FONT_PX);
        crate::platform::set_control_font(window, font)?;
        crate::platform::set_control_font(inner, font)?;
        // SAFETY: The adapter retains the image list until the control is detached.
        unsafe {
            SendMessageW(
                window,
                CBEM_SETIMAGELIST,
                0,
                widget.images.as_win32() as LPARAM,
            );
            SendMessageW(inner, CB_SETMINVISIBLE, 6, 0);
        }
        let scale = widget.scale();
        for (index, item) in choices.iter().enumerate() {
            let mut label = wide(&item.label);
            let width = crate::platform::measure_control_text(inner, &label[..label.len() - 1])?;
            let icon = item.image.map_or(I_IMAGENONE, |index| index as i32);
            let row = COMBOBOXEXITEMW {
                mask: CBEIF_TEXT | CBEIF_IMAGE | CBEIF_SELECTEDIMAGE,
                iItem: index as isize,
                pszText: label.as_mut_ptr(),
                iImage: icon,
                iSelectedImage: icon,
                ..Default::default()
            };
            // SAFETY: ComboBoxEx copies the row and string synchronously.
            if unsafe {
                SendMessageW(
                    window,
                    CBEM_INSERTITEMW,
                    0,
                    (&row as *const COMBOBOXEXITEMW) as LPARAM,
                )
            } < 0
            {
                return Err("Win32 ComboBoxEx rejected a choice".into());
            }
            widget.preferred_width = widget.preferred_width.max(f64::from(width) / scale);
        }
        let context = (&*widget.signal as *const Signal) as usize;
        // SAFETY: The boxed context stays alive until its parent subclass is removed.
        if unsafe { SetWindowSubclass(parent, Some(combo_notification), window as usize, context) }
            == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(widget)
    }

    fn scale(&self) -> f64 {
        // SAFETY: This control owns the live HWND.
        f64::from(unsafe { GetDpiForWindow(self.window) }.max(96)) / 96.
    }

    pub(super) fn selected(&self) -> Option<usize> {
        // SAFETY: This scalar query targets the inner combo owned by the wrapper.
        let index = unsafe { SendMessageW(self.signal.inner, CB_GETCURSEL, 0, 0) };
        usize::try_from(index).ok()
    }

    pub(super) fn select(&self, index: Option<usize>) -> Result<()> {
        // SAFETY: The ComboBoxEx wrapper forwards this scalar selection to its inner control.
        unsafe { SendMessageW(self.window, CB_SETCURSEL, index.unwrap_or(usize::MAX), 0) };
        if self.selected() != index {
            return Err("Win32 ComboBoxEx rejected selection".into());
        }
        Ok(())
    }

    pub(super) fn measure(&self) -> Result<Size> {
        crate::platform::ensure_control_font(self.signal.inner)?;
        // SAFETY: This scalar query returns the closed selection field's text height.
        let field_height =
            unsafe { SendMessageW(self.signal.inner, CB_GETITEMHEIGHT, usize::MAX, 0) };
        let (icon_width, icon_height) = self.images.dimensions();
        let height = (field_height as f64 / self.scale() + 6.).max(f64::from(icon_height) + 8.);
        Ok(Size::new(
            self.preferred_width + f64::from(icon_width) + 36.,
            height,
        ))
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        let scale = self.scale();
        let popup_height = (7. * size.height * scale).ceil().max(1.) as i32;
        // SAFETY: The window is live, and the native combo uses the extra height for its popup.
        if unsafe {
            SetWindowPos(
                self.window,
                null_mut(),
                (origin.x * scale).round() as i32,
                (origin.y * scale).round() as i32,
                (size.width * scale).ceil().max(1.) as i32,
                popup_height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) {
        // SAFETY: This widget owns the native window.
        unsafe {
            ShowWindow(self.window, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }

    pub(super) fn enable(&self, enabled: bool) {
        // SAFETY: The two native combo windows are owned by the wrapper.
        unsafe {
            EnableWindow(self.window, enabled.into());
            EnableWindow(self.signal.inner, enabled.into());
        }
    }

    pub(super) async fn wait_selection(&self) {
        let _ = self.changes.recv().await;
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        crate::platform::forget_control_font(self.signal.inner);
        crate::platform::forget_control_font(self.window);
        // SAFETY: Disconnect notifications and detach the live image list before destruction.
        unsafe {
            RemoveWindowSubclass(self.parent, Some(combo_notification), self.window as usize);
            SendMessageW(self.window, CBEM_SETIMAGELIST, 0, 0);
            DestroyWindow(self.window);
        }
    }
}

unsafe extern "system" fn combo_notification(
    parent: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    child: usize,
    data: usize,
) -> LRESULT {
    if message == WM_COMMAND && (wparam >> 16) as u32 == CBN_SELCHANGE {
        // SAFETY: The context remains owned while this subclass is installed.
        let signal = unsafe { &*(data as *const Signal) };
        if lparam as usize == child || lparam == signal.inner as LPARAM {
            let _ = signal.send.try_send(());
        }
    }
    // SAFETY: The native subclass supplies these parameters.
    unsafe { DefSubclassProc(parent, message, wparam, lparam) }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}
