use super::{CivilDateTime, Kind, Result};
use async_channel::{Receiver, Sender};
use std::{cell::Cell, io, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, SYSTEMTIME, WPARAM},
    UI::{
        Controls::{
            DATETIMEPICK_CLASSW, DTM_GETSYSTEMTIME, DTM_SETFORMATW, DTM_SETSYSTEMTIME,
            DTN_DATETIMECHANGE, DTS_SHORTDATEFORMAT, DTS_UPDOWN, GDT_VALID, ICC_DATE_CLASSES,
            INITCOMMONCONTROLSEX, InitCommonControlsEx, MCM_GETCURSEL, MCM_GETMINREQRECT,
            MCM_SETCURSEL, MCN_SELCHANGE, MCS_NOTODAYCIRCLE, MONTHCAL_CLASSW, NMHDR,
        },
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::EnableWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER,
            SendMessageW, SetWindowPos, ShowWindow, WM_NOTIFY, WS_CHILD, WS_TABSTOP, WS_VISIBLE,
        },
    },
};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

struct Observer {
    events: Sender<()>,
    suppressed: Cell<bool>,
}

pub(super) struct Backend {
    parent: HWND,
    window: HWND,
    kind: Kind,
    receiver: Receiver<()>,
    observer: Box<Observer>,
}

impl Backend {
    pub(super) fn new(parent: impl AsContainer, kind: Kind) -> Result<Self> {
        let classes = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_DATE_CLASSES,
        };
        if unsafe { InitCommonControlsEx(&classes) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let parent = parent.as_container().as_win32();
        let (class, style) = match kind {
            Kind::DateTime => (DATETIMEPICK_CLASSW, DTS_SHORTDATEFORMAT | DTS_UPDOWN),
            Kind::Month => (MONTHCAL_CLASSW, MCS_NOTODAYCIRCLE),
        };
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class,
                std::ptr::null(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | style,
                0,
                0,
                1,
                1,
                parent,
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let (events, receiver) = async_channel::bounded(1);
        let observer = Box::new(Observer {
            events,
            suppressed: Cell::new(false),
        });
        let backend = Self {
            parent,
            window: hwnd,
            kind,
            receiver,
            observer,
        };
        if unsafe {
            SetWindowSubclass(
                parent,
                Some(on_notification),
                hwnd as usize,
                (&*backend.observer as *const Observer) as usize,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        if kind == Kind::DateTime {
            let format = "yyyy'-'MM'-'dd' 'HH':'mm\0"
                .encode_utf16()
                .collect::<Vec<_>>();
            if unsafe { SendMessageW(hwnd, DTM_SETFORMATW, 0, format.as_ptr() as LPARAM) } == 0 {
                return Err("Win32 rejected the date and time format".into());
            }
        }
        Ok(backend)
    }

    pub(super) fn preferred_size(&self) -> Result<Size> {
        if self.kind == Kind::DateTime {
            return Ok(Size::new(192., 34.));
        }
        let (width, height) = self.month_extent()?;
        Ok(Size::new(
            (f64::from(width) / self.scale()).max(192.),
            (f64::from(height) / self.scale()).max(168.),
        ))
    }

    fn month_extent(&self) -> Result<(i32, i32)> {
        let mut rect = RECT::default();
        if unsafe {
            SendMessageW(
                self.window,
                MCM_GETMINREQRECT,
                0,
                &mut rect as *mut RECT as LPARAM,
            )
        } == 0
        {
            return Err("Could not measure the native month calendar".into());
        }
        Ok((rect.right - rect.left, rect.bottom - rect.top))
    }

    fn scale(&self) -> f64 {
        f64::from(unsafe { GetDpiForWindow(self.window) }.max(96)) / 96.
    }

    pub(super) fn set_rect(&self, origin: Point, size: Size) -> Result<()> {
        let scale = self.scale();
        let px = |value: f64| (value * scale).round() as i32;
        let (width, height) = if self.kind == Kind::Month {
            // Win32 chooses additional months from the supplied rectangle.
            // Use its measured single-month extent within the layout slot.
            self.month_extent()?
        } else {
            (px(size.width).max(1), px(size.height).max(1))
        };
        if unsafe {
            SetWindowPos(
                self.window,
                null_mut(),
                px(origin.x),
                px(origin.y),
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    pub(super) fn set_visible(&self, visible: bool) -> Result<()> {
        unsafe { ShowWindow(self.window, if visible { SW_SHOWNA } else { SW_HIDE }) };
        Ok(())
    }

    pub(super) fn set_enabled(&self, enabled: bool) -> Result<()> {
        unsafe { EnableWindow(self.window, enabled.into()) };
        Ok(())
    }

    pub(super) fn value(&self) -> Result<CivilDateTime> {
        let mut time = SYSTEMTIME::default();
        let param = &mut time as *mut SYSTEMTIME as LPARAM;
        let valid = unsafe {
            match self.kind {
                Kind::DateTime => {
                    SendMessageW(self.window, DTM_GETSYSTEMTIME, 0, param) == GDT_VALID as LRESULT
                }
                Kind::Month => SendMessageW(self.window, MCM_GETCURSEL, 0, param) != 0,
            }
        };
        if !valid {
            return Err("Win32 did not return a valid civil date".into());
        }
        Ok(CivilDateTime {
            year: time.wYear,
            month: time.wMonth.try_into()?,
            day: time.wDay.try_into()?,
            hour: time.wHour.try_into()?,
            minute: time.wMinute.try_into()?,
        })
    }

    pub(super) fn set_value(&self, value: CivilDateTime) -> Result<()> {
        let time = SYSTEMTIME {
            wYear: value.year,
            wMonth: value.month.into(),
            wDay: value.day.into(),
            wHour: value.hour.into(),
            wMinute: value.minute.into(),
            ..Default::default()
        };
        let param = &time as *const SYSTEMTIME as LPARAM;
        self.observer.suppressed.set(true);
        let result = unsafe {
            match self.kind {
                Kind::DateTime => {
                    SendMessageW(self.window, DTM_SETSYSTEMTIME, GDT_VALID as WPARAM, param)
                }
                Kind::Month => SendMessageW(self.window, MCM_SETCURSEL, 0, param),
            }
        };
        self.observer.suppressed.set(false);
        if result == 0 {
            return Err("Win32 rejected the civil date".into());
        }
        Ok(())
    }

    pub(super) async fn wait_changed(&self) {
        let _ = self.receiver.recv().await;
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        // Detach before releasing the observer address used by the native subclass.
        unsafe {
            RemoveWindowSubclass(self.parent, Some(on_notification), self.window as usize);
            DestroyWindow(self.window);
        }
    }
}

unsafe extern "system" fn on_notification(
    parent: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    control: usize,
    observer: usize,
) -> LRESULT {
    if msg == WM_NOTIFY && lparam != 0 {
        // WM_NOTIFY lends this header for the duration of the native call.
        let header = unsafe { &*(lparam as *const NMHDR) };
        if header.hwndFrom as usize == control
            && matches!(header.code, DTN_DATETIMECHANGE | MCN_SELCHANGE)
        {
            let observer = unsafe { &*(observer as *const Observer) };
            if !observer.suppressed.get() {
                let _ = observer.events.try_send(());
            }
        }
    }
    unsafe { DefSubclassProc(parent, msg, wparam, lparam) }
}
