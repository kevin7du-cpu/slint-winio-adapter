use super::Clip;
use crate::Result;
use std::{io, os::windows::ffi::OsStrExt, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::{
        Controls::{
            ACM_ISPLAYING, ACM_OPENW, ACM_PLAY, ACM_STOP, ACS_CENTER, ANIMATE_CLASSW,
            ICC_ANIMATE_CLASS, INITCOMMONCONTROLSEX, InitCommonControlsEx,
        },
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER,
            SendMessageW, SetWindowPos, ShowWindow, WS_CHILD, WS_VISIBLE,
        },
    },
};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

pub(super) struct Control {
    window: HWND,
    _clip: Clip,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, clip: Clip) -> Result<Self> {
        let request = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_ANIMATE_CLASS,
        };
        // SAFETY: This requests registration of the native animation window class.
        if unsafe { InitCommonControlsEx(&request) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let title: Vec<_> = name.encode_utf16().chain([0]).collect();
        // SAFETY: The child has a live native parent and a NUL-terminated title.
        let window = unsafe {
            CreateWindowExW(
                0,
                ANIMATE_CLASSW,
                title.as_ptr(),
                WS_CHILD | WS_VISIBLE | ACS_CENTER,
                0,
                0,
                clip.width as i32,
                clip.height as i32,
                parent.as_container().as_win32(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        if window.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let path: Vec<_> = clip
            .file
            .path()
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        let control = Self {
            window,
            _clip: clip,
        };
        // SAFETY: This uses a valid terminated path, and the clip file outlives the native view.
        if unsafe { SendMessageW(window, ACM_OPENW, 0, path.as_ptr() as LPARAM) } == 0 {
            return Err("Win32 Animation could not open the prepared AVI".into());
        }
        Ok(control)
    }

    pub(super) fn play(&self) -> Result<()> {
        // SAFETY: The arguments select indefinite playback across all clip frames.
        if !self.is_playing()
            && unsafe {
                SendMessageW(
                    self.window,
                    ACM_PLAY,
                    u32::MAX as usize,
                    0xFFFF0000_u32 as LPARAM,
                )
            } == 0
        {
            return Err("Win32 could not start animation playback".into());
        }
        Ok(())
    }

    pub(super) fn stop(&self) {
        // SAFETY: Stop is a scalar message on the owned control.
        unsafe { SendMessageW(self.window, ACM_STOP, 0, 0) };
    }

    pub(super) fn is_playing(&self) -> bool {
        // SAFETY: This is a scalar status query on the owned animation control.
        unsafe { SendMessageW(self.window, ACM_ISPLAYING, 0, 0) != 0 }
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        // SAFETY: The native child remains live during both synchronous queries.
        let scale = f64::from(unsafe { GetDpiForWindow(self.window) }.max(96)) / 96.;
        if unsafe {
            SetWindowPos(
                self.window,
                null_mut(),
                (origin.x * scale).round() as i32,
                (origin.y * scale).round() as i32,
                (size.width * scale).ceil().max(1.) as i32,
                (size.height * scale).ceil().max(1.) as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) {
        // SAFETY: The wrapper owns the live animation control.
        unsafe {
            ShowWindow(self.window, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.stop();
        // SAFETY: Close the native file and destroy the control before dropping the owned clip.
        unsafe {
            SendMessageW(self.window, ACM_OPENW, 0, 0);
            DestroyWindow(self.window);
        }
    }
}
